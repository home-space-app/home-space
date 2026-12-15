mod admin;
mod auth;
mod browser_login;
mod capabilities;
mod changes;
mod devices;
mod disks;
mod duplicates;
mod groups;
mod nodes;
mod search;
mod second_factor;
mod shared;
mod shares;
mod storage;
mod transfers;
mod trash;
mod uploads;
mod users;
mod vault;
mod webauthn;
mod ws;

use axum::{Json, Router, routing::get};
use protocol::Health;

use crate::{ApiError, AppState};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .merge(admin::routes())
        .merge(auth::routes())
        .merge(browser_login::routes())
        .merge(capabilities::routes())
        .merge(changes::routes())
        .merge(devices::routes())
        .merge(disks::routes())
        .merge(duplicates::routes())
        .merge(groups::routes())
        .merge(nodes::routes())
        .merge(trash::routes())
        .merge(transfers::routes())
        .merge(uploads::routes())
        .merge(users::routes())
        .merge(vault::routes())
        .merge(search::routes())
        .merge(second_factor::routes())
        .merge(webauthn::routes())
        .merge(shared::routes())
        .merge(shares::routes())
        .merge(storage::routes())
        .merge(ws::routes())
}

async fn health(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<Json<Health>, ApiError> {
    state.files.ping().await?;
    Ok(Json(Health::ok()))
}
