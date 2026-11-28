//! The vault that unlocks the caller's protected folders, and the folders themselves (feature
//! `protected_folders`).

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use uuid::Uuid;

use db::NodeId;
use protocol::{
    AddUnlocker, ChangeFolderPassword, ProtectFolder, ProtectedFolder, RotateVault, Vault,
    VaultQuery, VaultUnlocker,
};

use crate::{
    ApiError, AppState, browser,
    extract::{ApiJson, ApiPath, ApiQuery, AuthUser, Tenant},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/vault", get(vault))
        .route("/vault/unlockers", post(add_unlocker))
        .route("/vault/unlockers/{id}", delete(remove_unlocker))
        .route("/vault/rotate", post(rotate))
        .route("/protected", get(folders).post(protect))
        .route("/protected/{id}", delete(remove))
        .route("/protected/{id}/finish", post(finish))
        .route("/protected/{id}/unprotect", post(unprotect))
        .route("/protected/{id}/password", post(change_password))
}

/// The caller's vault: its epoch and unlockers, all useless without the keys. Phones only to
/// clients that ask for them.
async fn vault(
    tenant: Tenant,
    user: AuthUser,
    ApiQuery(query): ApiQuery<VaultQuery>,
) -> Result<Json<Vault>, ApiError> {
    Ok(Json(tenant.vault.vault(user.id, query.devices).await?))
}

/// Enables a folder key made on one of the tenant's pages, or sets the recovery key.
async fn add_unlocker(
    tenant: Tenant,
    user: AuthUser,
    headers: HeaderMap,
    ApiJson(request): ApiJson<AddUnlocker>,
) -> Result<(StatusCode, Json<VaultUnlocker>), ApiError> {
    let own_host = |rp_id: &str| browser::is_own_rp_id(rp_id, &headers, &tenant);
    let added = tenant
        .vault
        .add_unlocker(user.id, user.session_id, &request, own_host)
        .await?;
    Ok((StatusCode::CREATED, Json(added)))
}

async fn remove_unlocker(
    tenant: Tenant,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    tenant
        .vault
        .remove_unlocker(user.id, user.session_id, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replaces the vault key, such as after losing a security key.
async fn rotate(
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<RotateVault>,
) -> Result<Json<Vault>, ApiError> {
    Ok(Json(
        tenant
            .vault
            .rotate(user.id, user.session_id, &request)
            .await?,
    ))
}

async fn folders(tenant: Tenant, user: AuthUser) -> Result<Json<Vec<ProtectedFolder>>, ApiError> {
    Ok(Json(tenant.vault.folders(user.id).await?))
}

async fn protect(
    tenant: Tenant,
    user: AuthUser,
    ApiJson(request): ApiJson<ProtectFolder>,
) -> Result<(StatusCode, Json<ProtectedFolder>), ApiError> {
    let folder = tenant
        .vault
        .protect(user.id, user.session_id, &request)
        .await?;
    Ok((StatusCode::CREATED, Json(folder)))
}

/// Stores a password folder's secret wrapped for a new password by a client that opened it.
async fn change_password(
    tenant: Tenant,
    user: AuthUser,
    ApiPath(id): ApiPath<NodeId>,
    ApiJson(request): ApiJson<ChangeFolderPassword>,
) -> Result<Json<ProtectedFolder>, ApiError> {
    Ok(Json(
        tenant
            .vault
            .change_password(user.id, user.session_id, id, &request)
            .await?,
    ))
}

/// The client has replaced the folder's content with its encrypted form.
async fn finish(
    tenant: Tenant,
    user: AuthUser,
    ApiPath(id): ApiPath<NodeId>,
) -> Result<Json<ProtectedFolder>, ApiError> {
    Ok(Json(tenant.vault.finish(user.id, id).await?))
}

/// Starts replacing the folder's content with its decrypted form, which the client does
/// before it removes the protection.
async fn unprotect(
    tenant: Tenant,
    user: AuthUser,
    ApiPath(id): ApiPath<NodeId>,
) -> Result<Json<ProtectedFolder>, ApiError> {
    Ok(Json(
        tenant.vault.unprotect(user.id, user.session_id, id).await?,
    ))
}

/// Forgets the protection of a folder whose content is plain again.
async fn remove(
    tenant: Tenant,
    user: AuthUser,
    ApiPath(id): ApiPath<NodeId>,
) -> Result<StatusCode, ApiError> {
    tenant.vault.remove(user.id, user.session_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
