use axum::{
    Json, Router,
    http::StatusCode,
    routing::{delete, get, put},
};

use db::{GroupId, UserId};
use protocol::{CreateGroup, Group, GroupRef};

use crate::{
    ApiError, AppState,
    extract::{AdminUser, ApiJson, ApiPath, AuthUser, Tenant},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/groups", get(list_group_refs))
        .route("/admin/groups", get(list_groups).post(create_group))
        .route("/admin/groups/{id}", delete(delete_group))
        .route(
            "/admin/groups/{id}/members/{user_id}",
            put(add_member).delete(remove_member),
        )
}

async fn list_group_refs(tenant: Tenant, _user: AuthUser) -> Result<Json<Vec<GroupRef>>, ApiError> {
    Ok(Json(tenant.groups.group_refs().await?))
}

async fn list_groups(tenant: Tenant, _admin: AdminUser) -> Result<Json<Vec<Group>>, ApiError> {
    Ok(Json(tenant.groups.groups().await?))
}

async fn create_group(
    tenant: Tenant,
    _admin: AdminUser,
    ApiJson(request): ApiJson<CreateGroup>,
) -> Result<(StatusCode, Json<Group>), ApiError> {
    let created = tenant.groups.create(&request.name).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn delete_group(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<GroupId>,
) -> Result<StatusCode, ApiError> {
    tenant.groups.delete(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn add_member(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath((id, user)): ApiPath<(GroupId, UserId)>,
) -> Result<Json<Group>, ApiError> {
    Ok(Json(tenant.groups.add_member(id, user).await?))
}

async fn remove_member(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath((id, user)): ApiPath<(GroupId, UserId)>,
) -> Result<Json<Group>, ApiError> {
    Ok(Json(tenant.groups.remove_member(id, user).await?))
}
