use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code},
    },
    http::HeaderMap,
    response::Response,
    routing::get,
};
use tokio::{
    sync::broadcast::{Receiver, error::RecvError},
    time::{Instant, interval_at, timeout},
};
use uuid::Uuid;

use auth::{AuthError, Grant};
use cluster::ClusterRole;
use db::UserId;
use notifications::{Event, Hub, Presence};
use protocol::{ClientMessage, DeviceInfo, TicketRequest};

use crate::extract::ApiQuery;
use crate::{
    ApiError, AppState,
    browser::refuse_other_sites,
    extract::{AuthUser, Tenant, TicketQuery},
};

const PING_INTERVAL: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MESSAGE_BYTES: usize = 4096;
const MAX_SOCKETS_PER_USER: usize = 32;
const SESSION_ENDED: &str = "session ended";
const CREDENTIALS_EXPIRED: &str = "credentials expired";
/// The instance stopped taking writes: reconnecting reaches the new primary through the proxy.
const NOT_PRIMARY: &str = "not primary";

pub fn routes() -> Router<AppState> {
    Router::new().route("/ws", get(upgrade))
}

async fn upgrade(
    State(state): State<AppState>,
    tenant: Tenant,
    headers: HeaderMap,
    ApiQuery(query): ApiQuery<TicketQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    refuse_other_sites(&headers, &tenant)?;
    let ended = tenant.auth.ended_sessions();
    let (grant, lifetime) = match query.ticket {
        Some(ticket) => (
            tenant
                .auth
                .verify_ticket(&ticket, &TicketRequest::Events)
                .await?,
            tenant.auth.access_ttl().unsigned_abs(),
        ),
        None => {
            let user = AuthUser::from_headers(&headers, &tenant).await?;
            let grant = Grant {
                user_id: user.id,
                session_id: user.session_id,
                device_id: user.device_id,
            };
            (grant, remaining_lifetime(user.token_exp))
        }
    };
    let events = state
        .hub
        .subscribe_within(grant.user_id, MAX_SOCKETS_PER_USER)
        .ok_or(ApiError::TooManyConnections)?;
    let feeds = Feeds {
        events,
        ended,
        role: state.cluster.role.clone(),
    };
    let connection = Connection::new(state.hub, tenant, grant);
    Ok(ws
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| session(connection, socket, feeds, lifetime)))
}

fn remaining_lifetime(token_exp: i64) -> Duration {
    let expires_at = UNIX_EPOCH + Duration::from_secs(token_exp.unsigned_abs());
    expires_at
        .duration_since(SystemTime::now())
        .unwrap_or(Duration::ZERO)
}

struct Feeds {
    events: Receiver<Event>,
    ended: Receiver<UserId>,
    role: ClusterRole,
}

enum Step {
    Wait,
    Send(Message),
    Close(u16, &'static str),
    Stop,
}

async fn session(
    mut connection: Connection,
    mut socket: WebSocket,
    Feeds {
        mut events,
        mut ended,
        role,
    }: Feeds,
    lifetime: Duration,
) {
    let expiry = tokio::time::sleep(lifetime);
    tokio::pin!(expiry);
    let stopped_writing = role.stopped_writing();
    tokio::pin!(stopped_writing);
    let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    loop {
        let step = tokio::select! {
            biased;
            () = &mut expiry => Step::Close(close_code::AGAIN, CREDENTIALS_EXPIRED),
            () = &mut stopped_writing => Step::Close(close_code::AGAIN, NOT_PRIMARY),
            notice = ended.recv() => connection.on_session_notice(notice).await,
            _ = ping.tick() => connection.on_ping().await,
            event = events.recv() => connection.forward(event).await,
            incoming = socket.recv() => connection.on_message(incoming).await,
        };
        match step {
            Step::Wait => {}
            Step::Send(message) => {
                let sent = timeout(SEND_TIMEOUT, socket.send(message)).await;
                if !matches!(sent, Ok(Ok(()))) {
                    break;
                }
            }
            Step::Close(code, reason) => {
                close(&mut socket, code, reason).await;
                break;
            }
            Step::Stop => break,
        }
    }
    connection.went_offline().await;
}

struct Connection {
    hub: Hub,
    tenant: Tenant,
    grant: Grant,
    online: Option<(Uuid, Presence)>,
    unregistered: Option<DeviceInfo>,
    heard: Instant,
}

impl Connection {
    fn new(hub: Hub, tenant: Tenant, grant: Grant) -> Self {
        let online = grant
            .device_id
            .map(|device| (device, hub.connect(grant.user_id, device)));
        Self {
            hub,
            tenant,
            grant,
            online,
            unregistered: None,
            heard: Instant::now(),
        }
    }

    async fn forward(&self, event: Result<Event, RecvError>) -> Step {
        let event = match event {
            Ok(event) => event,
            Err(RecvError::Lagged(_)) => Event::Resync,
            Err(RecvError::Closed) => return Step::Stop,
        };
        serde_json::to_string(&event)
            .ok()
            .map_or(Step::Wait, |text| Step::Send(Message::text(text)))
    }

    async fn on_session_notice(&self, notice: Result<UserId, RecvError>) -> Step {
        let recheck = match notice {
            Ok(user) => user == self.grant.user_id,
            Err(RecvError::Lagged(_)) => true,
            Err(RecvError::Closed) => false,
        };
        if recheck && !self.still_live().await {
            Step::Close(close_code::POLICY, SESSION_ENDED)
        } else {
            Step::Wait
        }
    }

    async fn on_ping(&mut self) -> Step {
        if self.heard.elapsed() >= IDLE_TIMEOUT {
            return Step::Stop;
        }
        if !self.still_live().await {
            return Step::Close(close_code::POLICY, SESSION_ENDED);
        }
        if self.online.is_none() {
            self.register().await;
        }
        Step::Send(Message::Ping(Default::default()))
    }

    async fn on_message(&mut self, incoming: Option<Result<Message, axum::Error>>) -> Step {
        let message = match incoming {
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Step::Stop,
            Some(Ok(message)) => message,
        };
        self.heard = Instant::now();
        if let Message::Text(text) = &message
            && let Ok(ClientMessage::Hello { device }) = serde_json::from_str(text.as_str())
        {
            if self.online.is_none() {
                self.unregistered = Some(device);
                self.register().await;
            } else {
                self.record_client(&device).await;
            }
        }
        Step::Wait
    }

    async fn still_live(&self) -> bool {
        let live = self.tenant.auth.is_live(&self.grant).await;
        live.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "checking the websocket's session failed");
            false
        })
    }

    async fn register(&mut self) {
        let Some(device) = self.unregistered.take() else {
            return;
        };
        match self.tenant.auth.session_device(&self.grant, &device).await {
            Ok(id) => {
                let presence = self.hub.connect(self.grant.user_id, id);
                self.online = Some((id, presence));
            }
            Err(err @ AuthError::InvalidInput(_)) => {
                tracing::warn!(error = %err, "the websocket's hello names an invalid device");
            }
            Err(err) => {
                tracing::warn!(error = %err, "registering the websocket's device failed, will retry");
                self.unregistered = Some(device);
            }
        }
    }

    async fn record_client(&self, device: &DeviceInfo) {
        if let Err(err) = self.tenant.auth.session_device(&self.grant, device).await {
            tracing::warn!(error = %err, "recording the websocket's client version failed");
        }
    }

    async fn went_offline(self) {
        if let Some((device, presence)) = self.online {
            self.tenant.devices.seen(self.grant.user_id, device).await;
            drop(presence);
        }
    }
}

async fn close(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    let _ = timeout(SEND_TIMEOUT, socket.send(Message::Close(Some(frame)))).await;
}
