//! Disk health and server alerts (docs/todo/disk-health.md). The disks and the alerts belong to
//! the operator, like the instances: a hosted site's administrators get Not Found.

use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use time::OffsetDateTime;
use uuid::Uuid;

use db::TenantId;
use protocol::{
    AlertTestResult, Disk, DiskSample, DiskSamplesQuery, DisksOverview, ServerAlert, UpdateDisk,
};

use crate::extract::{AdminUser, ApiJson, ApiPath, ApiQuery, Tenant};
use crate::{ApiError, AppState};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/disks", get(overview))
        .route("/admin/disks/{id}", get(disk).patch(update_disk))
        .route("/admin/disks/{id}/samples", get(samples))
        .route("/admin/disks/{id}/report", get(report))
        .route("/admin/alerts", get(alerts))
        .route("/admin/alerts/test", post(send_test))
        .route("/admin/alerts/{id}/acknowledgement", post(acknowledge))
}

fn require_operator(tenant: &Tenant) -> Result<(), ApiError> {
    if tenant.id == TenantId::DEFAULT {
        Ok(())
    } else {
        Err(ApiError::NotFound)
    }
}

async fn overview(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
) -> Result<Json<DisksOverview>, ApiError> {
    require_operator(&tenant)?;
    Ok(Json(
        state.monitor.overview(OffsetDateTime::now_utc()).await?,
    ))
}

async fn disk(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<Disk>, ApiError> {
    require_operator(&tenant)?;
    Ok(Json(state.monitor.disk(id).await?))
}

async fn update_disk(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(update): ApiJson<UpdateDisk>,
) -> Result<Json<Disk>, ApiError> {
    require_operator(&tenant)?;
    let disk = match update.retired {
        Some(retired) => {
            state
                .monitor
                .set_retired(id, retired, OffsetDateTime::now_utc())
                .await?
        }
        None => state.monitor.disk(id).await?,
    };
    Ok(Json(disk))
}

async fn samples(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<DiskSamplesQuery>,
) -> Result<Json<Vec<DiskSample>>, ApiError> {
    require_operator(&tenant)?;
    let samples = state
        .monitor
        .samples(id, query.since, OffsetDateTime::now_utc())
        .await?;
    Ok(Json(samples))
}

async fn report(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_operator(&tenant)?;
    Ok(Json(state.monitor.report(id).await?))
}

async fn alerts(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
) -> Result<Json<Vec<ServerAlert>>, ApiError> {
    require_operator(&tenant)?;
    Ok(Json(state.monitor.alerts().await?))
}

async fn acknowledge(
    State(state): State<AppState>,
    tenant: Tenant,
    admin: AdminUser,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<ServerAlert>, ApiError> {
    require_operator(&tenant)?;
    let alert = state
        .monitor
        .acknowledge(id, admin.id, OffsetDateTime::now_utc())
        .await?;
    Ok(Json(alert))
}

async fn send_test(
    State(state): State<AppState>,
    tenant: Tenant,
    _admin: AdminUser,
) -> Result<Json<AlertTestResult>, ApiError> {
    require_operator(&tenant)?;
    Ok(Json(state.monitor.send_test().await))
}
