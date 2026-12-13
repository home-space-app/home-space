use std::{fmt::Display, time::Duration};

use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};

use api::AppState;
use cluster::ClusterRole;
use db::{Db, replication::Role};
use files::FileServices;
use monitoring::Monitor;
use search::SearchIndex;

use crate::config::Config;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);

/// The jobs run where writes happen: on a standalone server or a primary. A secondary gets their
/// effects as rows from its primary.
pub fn spawn(db: &Db, state: &AppState, config: &Config, role: &ClusterRole) {
    tokio::spawn(catch_up_search(state.search.clone(), role.clone()));
    tokio::spawn(prune(
        db.clone(),
        role.clone(),
        config.changes_retention_days.map(time::Duration::days),
        time::Duration::seconds(config.refresh_ttl_secs),
    ));
    tokio::spawn(expire_uploads(
        state.files.clone(),
        role.clone(),
        Duration::from_secs(config.upload_expiry_hours.saturating_mul(HOUR.as_secs())),
    ));
    tokio::spawn(expire_transfers(state.files.clone(), role.clone()));
    tokio::spawn(delete_users(state.files.clone(), role.clone()));
    tokio::spawn(prune_replication_log(db.clone(), role.clone()));
    tokio::spawn(watch_disks(state.monitor.clone()));
    tokio::spawn(thin_disk_history(state.monitor.clone()));
}

/// On every instance, whatever its role: each one checks the disks of its own host.
async fn watch_disks(monitor: Monitor) {
    let mut every_minute = interval(MINUTE);
    every_minute.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        every_minute.tick().await;
        let now = OffsetDateTime::now_utc();
        if let Err(err) = monitor.read_drop_file(now).await {
            tracing::error!(error = %err, "reading the disk health report failed");
        }
        if let Err(err) = monitor.check(now).await {
            tracing::error!(error = %err, "checking for disk health reports failed");
        }
    }
}

async fn thin_disk_history(monitor: Monitor) {
    let mut daily = interval(DAY);
    loop {
        daily.tick().await;
        report(
            (
                "thinned the disk history",
                "thinning the disk history failed",
            ),
            monitor.thin_history(OffsetDateTime::now_utc()).await,
        );
    }
}

async fn prune_replication_log(db: Db, role: ClusterRole) {
    let mut hourly = interval(HOUR);
    loop {
        hourly.tick().await;
        if role.current() == Some(Role::Primary) {
            report(
                (
                    "pruned the replication log",
                    "pruning the replication log failed",
                ),
                cluster::prune_log(&db).await,
            );
        }
    }
}

/// At start, and each time this instance starts taking writes: a secondary keeps no index of its
/// own, so a promoted one builds it.
async fn catch_up_search(search: SearchIndex, mut role: ClusterRole) {
    loop {
        if role.writes() {
            catch_up_search_once(&search).await;
        }
        let writing = role.writes();
        while role.writes() == writing {
            if !role.changed().await {
                return;
            }
        }
    }
}

async fn catch_up_search_once(search: &SearchIndex) {
    match search.catch_up().await {
        Ok(report) => tracing::info!(
            names_indexed = report.names_indexed,
            content_queued = report.content_queued,
            "search index is up to date"
        ),
        Err(err) => tracing::error!(error = %err, "search index catch-up failed"),
    }
}

async fn prune(
    db: Db,
    role: ClusterRole,
    retention: Option<time::Duration>,
    device_retention: time::Duration,
) {
    let mut daily = interval(DAY);
    loop {
        daily.tick().await;
        if !role.writes() {
            continue;
        }
        prune_once(&db, retention, device_retention).await;
    }
}

async fn prune_once(db: &Db, retention: Option<time::Duration>, device_retention: time::Duration) {
    let now = OffsetDateTime::now_utc();
    report(
        (
            "change journal compacted",
            "compacting the change journal failed",
        ),
        db.compact_changes().await,
    );
    if let Some(retention) = retention {
        report(
            ("change journal pruned", "pruning the change journal failed"),
            db.prune_changes(now - retention).await,
        );
    }
    report(
        (
            "removed expired sign-in state",
            "pruning sign-in state failed",
        ),
        db.prune_sign_ins().await,
    );
    report(
        (
            "removed expired sessions",
            "pruning expired sessions failed",
        ),
        db.prune_sessions().await,
    );
    report(
        (
            "removed old failed sign-in attempts",
            "pruning failed sign-in attempts failed",
        ),
        db.prune_login_attempts(now - auth::LOGIN_ATTEMPTS_MEMORY)
            .await,
    );
    report(
        (
            "forgot signed-out devices",
            "pruning signed-out devices failed",
        ),
        db.prune_devices(now - device_retention).await,
    );
}

async fn expire_uploads(files: FileServices, role: ClusterRole, expiry: Duration) {
    let mut hourly = interval(HOUR);
    loop {
        hourly.tick().await;
        if !role.writes() {
            continue;
        }
        report(
            (
                "expired unfinished uploads",
                "expiring unfinished uploads failed",
            ),
            files.uploads.expire_uploads(expiry).await,
        );
    }
}

async fn expire_transfers(files: FileServices, role: ClusterRole) {
    let mut hourly = interval(HOUR);
    loop {
        hourly.tick().await;
        if !role.writes() {
            continue;
        }
        report(
            ("expired transfers", "expiring transfers failed"),
            files
                .transfers
                .expire_transfers()
                .await
                .map(|expired| expired.len()),
        );
    }
}

async fn delete_users(files: FileServices, role: ClusterRole) {
    let mut every_minute = interval(MINUTE);
    every_minute.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        every_minute.tick().await;
        if !role.writes() {
            continue;
        }
        match files.delete_due_users().await {
            Ok(deleted) => {
                for user in deleted {
                    tracing::info!(%user, "deleted user and their files");
                }
            }
            Err(err) => tracing::error!(error = %err, "deleting users failed"),
        }
    }
}

fn report<N, E>((done, failed): (&str, &str), outcome: Result<N, E>)
where
    N: TryInto<u64>,
    E: Display,
{
    match outcome.map(|count| count.try_into().unwrap_or(u64::MAX)) {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, "{done}"),
        Err(err) => tracing::error!(error = %err, "{failed}"),
    }
}
