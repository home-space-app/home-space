//! A secondary keeps a copy of the primary and takes no requests of its own
//! (docs/todo/replication.md): every client request is answered with `503 not-primary`, so a
//! proxy with both instances as upstreams moves on to the primary. So does a fenced primary,
//! which is handing over or was replaced.

use axum::{
    extract::Request,
    middleware::Next,
    response::{IntoResponse, Response},
};
use cluster::{ClusterRole, wire};
use protocol::paths::API_PREFIX;

use crate::ApiError;

/// Still answered on a secondary: what monitoring and the other instances need.
const OPEN_ON_SECONDARY: [&str; 2] = ["/health", "/capabilities"];

pub async fn closed(role: ClusterRole, request: Request, next: Next) -> Response {
    if !role.writes() && !open(request.uri().path()) {
        return ApiError::NotPrimary.into_response();
    }
    next.run(request).await
}

fn open(path: &str) -> bool {
    if path.starts_with(&format!("{}/", wire::PREFIX)) {
        return true;
    }
    path.strip_prefix(API_PREFIX)
        .is_some_and(|rest| OPEN_ON_SECONDARY.contains(&rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_health_capabilities_and_the_cluster_are_open() {
        assert!(open("/api/v1/health"));
        assert!(open("/api/v1/capabilities"));
        assert!(open("/internal/cluster/log"));
        assert!(!open("/api/v1/nodes"));
        assert!(!open("/api/v1/healthy"));
        assert!(!open("/internal/clusterx"));
        assert!(!open("/"));
    }
}
