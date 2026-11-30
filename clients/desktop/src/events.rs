use std::{
    hash::{Hash, Hasher},
    time::Duration,
};

use iced::{
    Subscription,
    futures::{SinkExt, Stream, StreamExt, channel::mpsc::Sender},
};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{self, client::IntoClientRequest, http::HeaderValue, http::header::USER_AGENT},
};

use api_client::{ApiError, Client};
use protocol::{Event, TicketRequest};

const MIN_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);
const BUFFER: usize = 64;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const STABLE_AFTER: Duration = Duration::from_secs(20);

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Connection(Client);

#[derive(Debug, Clone)]
pub enum Live {
    Event(Box<Event>),
    SignedOut,
}

impl Hash for Connection {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.url("").hash(state);
    }
}

pub fn subscription(client: &Client) -> Subscription<Live> {
    Subscription::run_with(Connection(client.clone()), |connection| {
        listen(connection.0.clone())
    })
}

fn listen(client: Client) -> impl Stream<Item = Live> {
    iced::stream::channel(BUFFER, async move |mut output: Sender<Live>| {
        let mut delay = MIN_RETRY;
        let mut reconnecting = false;
        loop {
            match client.ticket(&TicketRequest::Events).await {
                Ok(ticket) => {
                    if let Some(mut socket) = open(&client.events_url(&ticket.ticket)).await
                        && greet(&client, &mut socket).await
                    {
                        let opened = Instant::now();
                        let resynced = !reconnecting
                            || output
                                .send(Live::Event(Box::new(Event::Resync)))
                                .await
                                .is_ok();
                        if !resynced || !forward(socket, &mut output).await {
                            break;
                        }
                        if opened.elapsed() >= STABLE_AFTER {
                            delay = MIN_RETRY;
                        }
                    }
                }
                Err(ApiError::Unauthorized) => {
                    let _ = output.send(Live::SignedOut).await;
                    break;
                }
                Err(_) => {}
            }
            reconnecting = true;
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(MAX_RETRY);
        }
    })
}

async fn open(url: &str) -> Option<Socket> {
    let mut request = url.into_client_request().ok()?;
    request.headers_mut().insert(
        USER_AGENT,
        HeaderValue::from_str(api_client::user_agent()).ok()?,
    );
    let (socket, _) = timeout(CONNECT_TIMEOUT, connect_async(request))
        .await
        .ok()?
        .ok()?;
    Some(socket)
}

async fn greet(client: &Client, socket: &mut Socket) -> bool {
    match client.hello() {
        Some(hello) => matches!(
            timeout(
                CONNECT_TIMEOUT,
                socket.send(tungstenite::Message::text(hello))
            )
            .await,
            Ok(Ok(()))
        ),
        None => true,
    }
}

async fn forward(mut socket: Socket, output: &mut Sender<Live>) -> bool {
    while let Ok(Some(Ok(message))) = timeout(IDLE_TIMEOUT, socket.next()).await {
        if let tungstenite::Message::Text(text) = message
            && let Ok(event) = serde_json::from_str::<Event>(&text)
            && output.send(Live::Event(Box::new(event))).await.is_err()
        {
            return false;
        }
    }
    true
}
