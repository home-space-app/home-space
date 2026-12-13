use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{delete, get, put},
};

use db::{Db, TenantId, UserId};
use protocol::{
    Account, AccountDevice, ClusterInstance, ClusterStatus, CreateAccount, DatabaseStatus,
    DiskStatus, ServerStatus, SetPassword, UpdateAccount, UserStorage,
};

use crate::extract::{ApiJson, ApiPath};
use crate::{
    ApiError, AppState,
    extract::{AdminUser, Tenant},
    support::{
        convert::{account, usage},
        disk::disk_space,
    },
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/status", get(status))
        .route("/admin/users", get(list_accounts).post(create_account))
        .route(
            "/admin/users/{id}",
            get(get_account)
                .patch(update_account)
                .delete(delete_account),
        )
        .route("/admin/users/{id}/password", put(set_password))
        .route(
            "/admin/users/{id}/second-factors",
            delete(reset_second_factors),
        )
        .route("/admin/users/{id}/devices", get(account_devices))
        .route("/admin/users/{id}/deletion", delete(cancel_deletion))
}

async fn list_accounts(tenant: Tenant, _admin: AdminUser) -> Result<Json<Vec<Account>>, ApiError> {
    let accounts = tenant.accounts.accounts().await?;
    Ok(Json(accounts.into_iter().map(account).collect()))
}

async fn get_account(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
) -> Result<Json<Account>, ApiError> {
    Ok(Json(account(tenant.accounts.account(id).await?)))
}

async fn create_account(
    tenant: Tenant,
    _admin: AdminUser,
    ApiJson(request): ApiJson<CreateAccount>,
) -> Result<(StatusCode, Json<Account>), ApiError> {
    let created = tenant.accounts.create(&request).await?;
    Ok((StatusCode::CREATED, Json(account(created))))
}

async fn update_account(
    tenant: Tenant,
    admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
    ApiJson(request): ApiJson<UpdateAccount>,
) -> Result<Json<Account>, ApiError> {
    let updated = tenant.accounts.update(admin.id, id, &request).await?;
    Ok(Json(account(updated)))
}

async fn set_password(
    tenant: Tenant,
    admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
    ApiJson(request): ApiJson<SetPassword>,
) -> Result<StatusCode, ApiError> {
    tenant.accounts.account(id).await?;
    tenant
        .auth
        .require_recent_sign_in(admin.id, admin.session_id)
        .await?;
    tenant.accounts.set_password(id, &request.password).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_second_factors(
    tenant: Tenant,
    admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
) -> Result<StatusCode, ApiError> {
    tenant.accounts.account(id).await?;
    tenant
        .auth
        .require_recent_sign_in(admin.id, admin.session_id)
        .await?;
    tenant.auth.reset_second_factors(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn account_devices(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
) -> Result<Json<Vec<AccountDevice>>, ApiError> {
    let devices = tenant.accounts.devices(id).await?;
    Ok(Json(
        devices
            .into_iter()
            .map(|device| AccountDevice {
                id: device.id,
                name: device.name,
                platform: device.platform,
                last_seen_at: device.last_seen_at,
                signed_in: device.signed_in,
            })
            .collect(),
    ))
}

async fn delete_account(
    tenant: Tenant,
    admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
) -> Result<Json<Account>, ApiError> {
    let marked = tenant.accounts.schedule_deletion(admin.id, id).await?;
    Ok(Json(account(marked)))
}

async fn cancel_deletion(
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<UserId>,
) -> Result<Json<Account>, ApiError> {
    Ok(Json(account(tenant.accounts.cancel_deletion(id).await?)))
}

async fn status(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
) -> Result<Json<ServerStatus>, ApiError> {
    let report = tenant.accounts.storage_report().await?;
    // The instances are the operator's, like the disk; a hosted site's admins do not see them.
    let operator = tenant.id == TenantId::DEFAULT;
    let cluster = if operator {
        cluster_status(&state.cluster.db)
            .await
            .map_err(files::FilesError::from)?
    } else {
        None
    };
    let disk_health = if operator {
        Some(
            state
                .monitor
                .summary(time::OffsetDateTime::now_utc())
                .await?,
        )
    } else {
        None
    };
    Ok(Json(ServerStatus {
        version: state.info.version.clone(),
        started_at: state.info.started_at,
        disk: DiskStatus {
            path: state.files.store().root().display().to_string(),
            space: disk_space(&state).await,
        },
        users: report
            .users
            .into_iter()
            .map(|user| UserStorage {
                id: user.id,
                username: user.username,
                is_admin: user.is_admin,
                external: user.external,
                usage: usage(user.usage),
            })
            .collect(),
        config: state.info.config.clone(),
        database: DatabaseStatus {
            version: report.database.version,
            size_bytes: u64::try_from(report.database.size_bytes).ok(),
            migrations: report.database.migrations,
        },
        cluster,
        disk_health,
    }))
}

async fn cluster_status(db: &Db) -> Result<Option<ClusterStatus>, db::DbError> {
    let Some(state) = db.cluster_state().await? else {
        return Ok(None);
    };
    let head = if state.role == db::replication::Role::Primary {
        db.log_position().await?.map(|position| position.seq)
    } else {
        state.applied_seq
    };
    let instances = db
        .members()
        .await?
        .into_iter()
        .filter(|member| Some(member.id) != state.member_id)
        .map(|member| ClusterInstance {
            name: member.name,
            url: member.url,
            last_seen_at: member.last_seen_at,
            applied_seq: member.applied_seq,
            pending_blobs: member.pending_blobs,
            version: member.version,
        })
        .collect();
    Ok(Some(ClusterStatus {
        name: state.name,
        role: state.role.as_str().to_owned(),
        epoch: state.epoch,
        fenced: state.fenced,
        head,
        url: state.url,
        instances,
    }))
}
