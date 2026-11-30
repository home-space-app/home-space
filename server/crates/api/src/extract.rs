mod admin_user;
mod auth_user;
mod client_ip;
mod json;
mod path;
mod query;
mod tenant;

pub use admin_user::AdminUser;
pub use auth_user::AuthUser;
pub use client_ip::ClientIp;
pub use json::ApiJson;
pub use path::ApiPath;
pub use protocol::TicketQuery;
pub use query::ApiQuery;
pub use tenant::Tenant;

use axum::http::HeaderMap;

fn last_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get_all(name).iter().next_back()?.to_str().ok()
}

fn last_entry(list: &str) -> &str {
    list.rsplit(',').next().unwrap_or(list).trim()
}
