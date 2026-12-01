mod browser;
mod dispatch;
mod error;
mod extract;
mod headers;
mod routes;
mod secondary;
mod state;
mod support;
mod tenants;

pub use dispatch::EventDispatcher;
pub use error::ApiError;
use headers::WebPolicy;
pub use state::{AppState, ServerInfo};
pub use tenants::{Resolved, SharedServices, TenantContext, TenantMode, Tenants, normalize_host};

use std::path::Path;

use cluster::ClusterRole;

use axum::{
    Router,
    extract::Request,
    middleware::{Next, from_fn},
};
use protocol::paths::API_PREFIX;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing::info_span;

const INDEX_FILE: &str = "index.html";

pub fn router(state: AppState) -> Router {
    let role = state.cluster.role.clone();
    finish(api(state), WebPolicy::default(), role)
}

fn api(state: AppState) -> Router {
    let cluster = cluster::routes(state.cluster.clone());
    Router::new()
        .nest(
            API_PREFIX,
            routes::routes()
                .fallback(|| async { ApiError::NotFound })
                .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed }),
        )
        .with_state(state)
        .merge(cluster)
}

fn finish(router: Router, web: WebPolicy, role: ClusterRole) -> Router {
    router
        .layer(from_fn(move |request: Request, next: Next| {
            secondary::closed(role.clone(), request, next)
        }))
        .layer(from_fn(error::with_instance))
        .layer(from_fn(move |request: Request, next: Next| {
            headers::secure(web.clone(), request, next)
        }))
        .layer(
            TraceLayer::new_for_http().make_span_with(|request: &Request| {
                info_span!(
                    "request",
                    method = %request.method(),
                    path = request.uri().path(),
                )
            }),
        )
}

pub fn router_with_web(mut state: AppState, web_root: &Path) -> Router {
    state.serves_web = true;
    let index = web_root.join(INDEX_FILE);
    let web = WebPolicy::for_index(&index);
    let files = ServeDir::new(web_root).fallback(ServeFile::new(index));
    let role = state.cluster.role.clone();
    finish(api(state).fallback_service(files), web, role)
}
