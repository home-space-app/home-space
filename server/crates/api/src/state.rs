use std::sync::Arc;

use cluster::ClusterServer;
use files::FileServices;
use monitoring::Monitor;
use notifications::Hub;
use search::SearchIndex;

use crate::Tenants;

#[derive(Clone, Debug)]
pub struct AppState {
    pub tenants: Tenants,
    pub files: FileServices,
    pub hub: Hub,
    pub search: SearchIndex,
    pub info: Arc<ServerInfo>,
    pub trust_forwarded_for: bool,
    pub serves_web: bool,
    pub cluster: ClusterServer,
    pub monitor: Monitor,
}

#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub version: String,
    pub started_at: time::OffsetDateTime,
    pub config: protocol::ServerConfig,
}
