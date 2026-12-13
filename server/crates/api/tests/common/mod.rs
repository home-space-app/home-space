#![allow(dead_code)]

pub mod idp;

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header::AUTHORIZATION},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use api::AppState;
use auth::{AuthConfig, AuthService, SecretBox};
use cluster::{ClusterRole, ClusterServer, Unchecked};
use db::{Db, TenantDomain, TenantId};
use events::Events;
use files::{BlobStore, FileServices, FilesConfig};
use monitoring::{Monitor, MonitorConfig};
use notifications::Hub;
use search::SearchIndex;

pub const PASSWORD: &str = "password-123";
pub const UPLOAD_CHUNK: u64 = 4;

pub const HOST_A: &str = "files.example.com";
pub const HOST_B: &str = "cloud.other.org";
pub const HOST_UNAVAILABLE: &str = "closed.example.net";
const JWT_SECRET: &[u8] = b"integration-test-secret-integration";
const SECRETS_KEY: &str = "kq3ZcV0m8Tn1yWfLr7uGxP2aHs9EoJd4BbNiC6tM5QzK";

#[derive(Clone)]
pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub db: Db,
    pub auth: AuthService,
    pub host: Option<&'static str>,
    _storage: Arc<tempfile::TempDir>,
}

pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    pub fn location(&self) -> String {
        self.headers
            .get("location")
            .and_then(|value| value.to_str().ok())
            .expect("location header")
            .to_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub async fn setup(db: Db) -> TestApp {
    setup_with(db, |auth| auth).await
}

pub async fn setup_with(db: Db, configure: impl FnOnce(AuthService) -> AuthService) -> TestApp {
    let auth = configure(
        AuthService::new(db.clone(), auth_config(TenantId::DEFAULT))
            .expect("auth")
            .with_secrets_key(Some(secrets_key())),
    );
    build(db, auth.clone(), None, |shared| {
        api::Tenants::single(tenant(TenantId::DEFAULT, Vec::new(), &auth, shared))
    })
    .await
}

pub async fn setup_at(db: Db, public_url: &str) -> TestApp {
    let auth = AuthService::new(db.clone(), auth_config(TenantId::DEFAULT))
        .expect("auth")
        .with_secrets_key(Some(secrets_key()));
    let public_url = public_url.to_owned();
    build(db, auth.clone(), None, |shared| {
        api::Tenants::single(api::TenantContext::new(
            TenantId::DEFAULT,
            "Tenant 1".to_owned(),
            Vec::new(),
            Some(public_url),
            auth.clone(),
            shared,
        ))
    })
    .await
}

pub async fn setup_two_tenants(db: Db) -> (TestApp, TestApp) {
    let other = add_tenant(&db, "Other").await;
    let closed = add_tenant(&db, "Closed").await;
    let a = AuthService::new(db.clone(), auth_config(TenantId::DEFAULT))
        .expect("auth")
        .with_secrets_key(Some(secrets_key()));
    let b = a
        .for_tenant(auth_config(other))
        .with_secrets_key(Some(secrets_key()));
    let domains = [
        domain(HOST_A, TenantId::DEFAULT),
        domain(HOST_B, other),
        domain(HOST_UNAVAILABLE, closed),
    ];
    let app_a = build(db, a.clone(), Some(HOST_A), |shared| {
        api::Tenants::new(
            api::TenantMode::Host,
            vec![
                tenant(TenantId::DEFAULT, vec![HOST_A.to_owned()], &a, shared),
                tenant(other, vec![HOST_B.to_owned()], &b, shared),
            ],
            &domains,
        )
    })
    .await;
    let app_b = TestApp {
        auth: b,
        host: Some(HOST_B),
        ..app_a.clone()
    };
    (app_a, app_b)
}

async fn add_tenant(db: &Db, name: &str) -> TenantId {
    db::testing::add_tenant(db, name).await.expect("tenant")
}

fn domain(domain: &str, tenant_id: TenantId) -> TenantDomain {
    TenantDomain {
        domain: domain.to_owned(),
        tenant_id,
        is_primary: true,
    }
}

fn secrets_key() -> Arc<SecretBox> {
    Arc::new(SecretBox::new(SECRETS_KEY))
}

fn auth_config(tenant: TenantId) -> AuthConfig {
    AuthConfig {
        tenant,
        jwt_secret: JWT_SECRET.to_vec(),
        access_ttl: time::Duration::minutes(15),
        refresh_ttl: time::Duration::days(30),
    }
}

fn tenant(
    id: TenantId,
    domains: Vec<String>,
    auth: &AuthService,
    shared: &api::SharedServices,
) -> api::TenantContext {
    let public_url = domains.first().map(|domain| format!("https://{domain}"));
    api::TenantContext::new(
        id,
        format!("Tenant {id}"),
        domains,
        public_url,
        auth.clone(),
        shared,
    )
}

async fn build(
    db: Db,
    auth: AuthService,
    host: Option<&'static str>,
    tenants: impl FnOnce(&api::SharedServices) -> api::Tenants,
) -> TestApp {
    let storage = tempfile::tempdir().expect("tempdir");
    let store = BlobStore::open(storage.path()).await.expect("store");
    let health_dir = storage.path().join("health");
    let (search, _worker) = SearchIndex::start(db.clone(), store.clone(), Vec::new());
    let hub = Hub::new();
    let events = Events::new(api::EventDispatcher::new(hub.clone(), search.clone()));
    let config = FilesConfig {
        chunk_bytes: UPLOAD_CHUNK,
        ..FilesConfig::new(1024 * 1024)
    };
    let files = FileServices::new(db.clone(), store.clone(), config, events.clone());
    let tenants = tenants(&api::SharedServices {
        db: db.clone(),
        nodes: files.nodes.clone(),
        uploads: files.uploads.clone(),
        hub: hub.clone(),
        events,
        deletion_delay: time::Duration::minutes(10),
    });
    let cluster = ClusterServer {
        db: db.clone(),
        files: files.clone(),
        role: ClusterRole::fixed(None),
        settings: Arc::new(Unchecked),
    };
    let monitor = Monitor::new(
        db.clone(),
        hub.clone(),
        MonitorConfig {
            drop_dir: health_dir,
            webhook: None,
        },
    );
    let state = AppState {
        tenants,
        files,
        hub,
        search,
        info: Arc::new(api::ServerInfo {
            version: "0.0.0-test".to_owned(),
            started_at: time::OffsetDateTime::now_utc(),
            config: protocol::ServerConfig {
                max_upload_bytes: 1024 * 1024,
                upload_chunk_bytes: UPLOAD_CHUNK,
                upload_expiry_hours: 24,
                transfer_ttl_hours: 24,
                max_transfer_bytes: None,
                changes_retention_days: None,
                user_deletion_delay_minutes: 10,
                password_login: true,
                oidc: None,
                access_ttl_secs: 900,
                refresh_ttl_secs: 30 * 24 * 3600,
                secrets_key: true,
                public_url: None,
                bind: "127.0.0.1:0".to_owned(),
                published_port: None,
                storage: protocol::StorageBackend::Local,
            },
        }),
        trust_forwarded_for: true,
        serves_web: false,
        cluster,
        monitor,
    };
    TestApp {
        router: api::router(state.clone()),
        state,
        db,
        auth,
        host,
        _storage: Arc::new(storage),
    }
}

impl TestApp {
    pub fn storage(&self) -> &std::path::Path {
        self._storage.path()
    }

    /// The same app on an instance with this cluster role.
    pub fn with_role(&self, role: Option<db::replication::Role>) -> Self {
        let mut state = self.state.clone();
        state.cluster.role = ClusterRole::fixed(role);
        Self {
            router: api::router(state.clone()),
            state,
            ..self.clone()
        }
    }

    pub fn with_web(&self, dir: &tempfile::TempDir) -> Self {
        std::fs::write(dir.path().join("index.html"), "<html>home-space</html>").expect("index");
        Self {
            router: api::router_with_web(self.state.clone(), dir.path()),
            ..self.clone()
        }
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Body,
        content_type: Option<&str>,
    ) -> Response {
        self.send_with(method, uri, token, body, content_type, &[])
            .await
    }

    pub async fn send_with(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Body,
        content_type: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().method(method).uri(uri);
        let names_host = extra_headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("host"));
        if let Some(host) = self.host.filter(|_| !names_host) {
            request = request.header("host", host);
        }
        for (name, value) in extra_headers {
            request = request.header(*name, *value);
        }
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(content_type) = content_type {
            request = request.header("content-type", content_type);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        Response {
            status,
            headers,
            body,
        }
    }

    pub async fn json(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        payload: Value,
    ) -> Response {
        self.send(
            method,
            uri,
            token,
            Body::from(payload.to_string()),
            Some("application/json"),
        )
        .await
    }

    pub async fn get(&self, uri: &str, token: &str) -> Response {
        self.send(Method::GET, uri, Some(token), Body::empty(), None)
            .await
    }

    pub async fn user_token(&self, username: &str) -> String {
        self.auth
            .create_user(username, PASSWORD)
            .await
            .expect("create user");
        let response = self
            .json(
                Method::POST,
                "/api/v1/auth/login",
                None,
                json!({ "username": username, "password": PASSWORD }),
            )
            .await;
        response.json()["access_token"]
            .as_str()
            .expect("access token")
            .to_owned()
    }

    pub async fn sign_in_from(&self, username: &str, device: uuid::Uuid, name: &str) -> String {
        self.auth.create_user(username, PASSWORD).await.ok();
        let response = self
            .json(
                Method::POST,
                "/api/v1/auth/login",
                None,
                json!({
                    "username": username,
                    "password": PASSWORD,
                    "device": { "id": device, "name": name, "platform": "desktop-linux" },
                }),
            )
            .await;
        assert_eq!(response.status, StatusCode::OK);
        response.json()["access_token"]
            .as_str()
            .expect("access")
            .to_owned()
    }

    pub async fn user_id(&self, username: &str) -> db::UserId {
        self.db
            .find_user_by_username(self.auth.tenant(), username)
            .await
            .expect("lookup")
            .expect("user")
            .id
    }

    pub async fn upload(&self, token: &str, query: &str, content: &'static str) -> Response {
        self.upload_as(token, query, content, "application/octet-stream")
            .await
    }

    pub async fn upload_as(
        &self,
        token: &str,
        query: &str,
        content: &'static str,
        content_type: &str,
    ) -> Response {
        self.send(
            Method::POST,
            &format!("/api/v1/files?{query}"),
            Some(token),
            Body::from(content),
            Some(content_type),
        )
        .await
    }
}

pub const SHORT_WAIT: Duration = Duration::from_millis(300);
