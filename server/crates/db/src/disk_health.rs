//! The disks of this instance's host, their history and the collector's last report
//! (docs/todo/disk-health.md). Local tables, see `replication::tables`.

use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use protocol::{Disk, DiskHealth, DiskKind, DiskReading, DiskRole, DiskSample, Finding};

use crate::{Db, DbError, params::DbTime};

const ROLE_SEPARATOR: char = ',';
const ROLE_DATA: &str = "data";
const ROLE_DATABASE: &str = "database";
const ROLE_SYSTEM: &str = "system";

macro_rules! disk_columns {
    () => {
        "id, identity, host, kind, model, serial, firmware, capacity_bytes, roles, device, health, \
         findings, reading, reading_message, power_on_hours, temperature_c, first_seen, last_seen, \
         retired_at"
    };
}

macro_rules! sample_columns {
    () => {
        "taken_at, power_on_hours, temperature_c, reallocated, pending, offline_uncorrectable, \
         reported_uncorrect, crc_errors, spin_retry, program_erase_failures, media_errors, \
         error_log_entries, unsafe_shutdowns, percentage_used, available_spare, bytes_written"
    };
}

macro_rules! thin_samples {
    ($same_day:literal) => {
        concat!(
            "DELETE FROM disk_samples WHERE taken_at < $1 AND EXISTS (\
             SELECT 1 FROM disk_samples earlier WHERE earlier.disk_id = disk_samples.disk_id \
             AND earlier.taken_at < disk_samples.taken_at AND ",
            $same_day,
            ")"
        )
    };
}

/// One check of a disk, as the monitor stores it.
#[derive(Clone, Copy, Debug)]
pub struct DiskCheck<'a> {
    pub identity: &'a str,
    pub host: &'a str,
    pub kind: DiskKind,
    pub model: Option<&'a str>,
    pub serial: Option<&'a str>,
    pub firmware: Option<&'a str>,
    pub capacity_bytes: Option<u64>,
    pub roles: &'a [DiskRole],
    pub device: Option<&'a str>,
    pub health: DiskHealth,
    pub findings: &'a [Finding],
    pub reading: DiskReading,
    pub reading_message: Option<&'a str>,
    pub power_on_hours: Option<u64>,
    pub temperature_c: Option<i32>,
    /// smartctl's JSON; when absent the previous one is kept.
    pub last_report: Option<&'a str>,
    pub at: OffsetDateTime,
}

/// The collector's last report.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct CollectorRecord {
    pub host: String,
    pub collected_at: OffsetDateTime,
    pub received_at: OffsetDateTime,
    pub collector_version: String,
    pub smartctl_version: Option<String>,
}

#[derive(FromRow)]
struct DiskRow {
    id: Uuid,
    identity: String,
    host: String,
    kind: DiskKind,
    model: Option<String>,
    serial: Option<String>,
    firmware: Option<String>,
    capacity_bytes: Option<i64>,
    roles: String,
    device: Option<String>,
    health: DiskHealth,
    findings: String,
    reading: DiskReading,
    reading_message: Option<String>,
    power_on_hours: Option<i64>,
    temperature_c: Option<i32>,
    first_seen: OffsetDateTime,
    last_seen: OffsetDateTime,
    retired_at: Option<OffsetDateTime>,
}

/// A disk with the identity the collector knows it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredDisk {
    pub identity: String,
    pub disk: Disk,
}

#[derive(FromRow)]
struct SampleRow {
    taken_at: OffsetDateTime,
    power_on_hours: Option<i64>,
    temperature_c: Option<i32>,
    reallocated: Option<i64>,
    pending: Option<i64>,
    offline_uncorrectable: Option<i64>,
    reported_uncorrect: Option<i64>,
    crc_errors: Option<i64>,
    spin_retry: Option<i64>,
    program_erase_failures: Option<i64>,
    media_errors: Option<i64>,
    error_log_entries: Option<i64>,
    unsafe_shutdowns: Option<i64>,
    percentage_used: Option<i32>,
    available_spare: Option<i32>,
    bytes_written: Option<i64>,
}

impl Db {
    /// Stores a check of the disk with `check.identity`, adding the disk when it is new. A disk
    /// that reports again is no longer retired.
    pub async fn save_disk_check(&self, check: &DiskCheck<'_>) -> Result<Uuid, DbError> {
        let findings = serde_json::to_string(check.findings)
            .map_err(|err| DbError::Unreadable(format!("storing findings: {err}")))?;
        let at = DbTime::from(check.at);
        let id = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO disks (id, identity, host, kind, model, serial, firmware, capacity_bytes, \
             roles, device, health, findings, reading, reading_message, power_on_hours, \
             temperature_c, last_report, first_seen, last_seen) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
             $18, $18) \
             ON CONFLICT (identity) DO UPDATE SET host = EXCLUDED.host, kind = EXCLUDED.kind, \
             model = EXCLUDED.model, serial = EXCLUDED.serial, firmware = EXCLUDED.firmware, \
             capacity_bytes = EXCLUDED.capacity_bytes, roles = EXCLUDED.roles, \
             device = EXCLUDED.device, health = EXCLUDED.health, findings = EXCLUDED.findings, \
             reading = EXCLUDED.reading, reading_message = EXCLUDED.reading_message, \
             power_on_hours = EXCLUDED.power_on_hours, temperature_c = EXCLUDED.temperature_c, \
             last_report = COALESCE(EXCLUDED.last_report, disks.last_report), \
             last_seen = EXCLUDED.last_seen, retired_at = NULL \
             RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(check.identity)
        .bind(check.host)
        .bind(check.kind)
        .bind(check.model)
        .bind(check.serial)
        .bind(check.firmware)
        .bind(check.capacity_bytes.and_then(to_stored))
        .bind(roles_text(check.roles))
        .bind(check.device)
        .bind(check.health)
        .bind(findings.as_str())
        .bind(check.reading)
        .bind(check.reading_message)
        .bind(check.power_on_hours.and_then(to_stored))
        .bind(check.temperature_c)
        .bind(check.last_report)
        .bind(at)
        .fetch_one(pool)
        .await
        })?;
        Ok(id)
    }

    /// The disks not marked as removed, in the order they were first seen.
    pub async fn disks(&self) -> Result<Vec<StoredDisk>, DbError> {
        let rows = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, DiskRow>(
            concat!(
                "SELECT ",
                disk_columns!(),
                " FROM disks WHERE retired_at IS NULL ORDER BY first_seen, id"
            )
        )
        .fetch_all(pool)
        .await)?;
        rows.into_iter().map(StoredDisk::try_from).collect()
    }

    pub async fn disk(&self, id: Uuid) -> Result<Option<StoredDisk>, DbError> {
        let row = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, DiskRow>(
            concat!("SELECT ", disk_columns!(), " FROM disks WHERE id = $1")
        )
        .bind(id)
        .fetch_optional(pool)
        .await)?;
        row.map(StoredDisk::try_from).transpose()
    }

    pub async fn disk_by_identity(&self, identity: &str) -> Result<Option<StoredDisk>, DbError> {
        let row = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, DiskRow>(
            concat!(
                "SELECT ",
                disk_columns!(),
                " FROM disks WHERE identity = $1"
            )
        )
        .bind(identity)
        .fetch_optional(pool)
        .await)?;
        row.map(StoredDisk::try_from).transpose()
    }

    /// smartctl's JSON of the disk's latest check that had data.
    pub async fn disk_report(&self, id: Uuid) -> Result<Option<String>, DbError> {
        let report = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<
            _,
            Option<String>,
        >(
            "SELECT last_report FROM disks WHERE id = $1"
        )
        .bind(id)
        .fetch_optional(pool)
        .await)?;
        Ok(report.flatten())
    }

    /// Marks a disk as taken out of the server; `None` when there is no such disk.
    pub async fn retire_disk(
        &self,
        id: Uuid,
        at: OffsetDateTime,
    ) -> Result<Option<StoredDisk>, DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE disks SET retired_at = COALESCE(retired_at, $2) WHERE id = $1"
        )
        .bind(id)
        .bind(DbTime::from(at))
        .execute(pool)
        .await
        .map(drop))?;
        self.disk(id).await
    }

    /// Undoes `retire_disk`; `None` when there is no such disk.
    pub async fn restore_disk(&self, id: Uuid) -> Result<Option<StoredDisk>, DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE disks SET retired_at = NULL WHERE id = $1"
        )
        .bind(id)
        .execute(pool)
        .await
        .map(drop))?;
        self.disk(id).await
    }

    /// Adds a check's counters; a second sample at the same time (a report read twice) is
    /// ignored.
    pub async fn add_disk_sample(&self, disk: Uuid, sample: &DiskSample) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(concat!(
            "INSERT INTO disk_samples (disk_id, ",
            sample_columns!(),
            ") VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
             $17) ON CONFLICT (disk_id, taken_at) DO NOTHING"
        ))
        .bind(disk)
        .bind(DbTime::from(sample.taken_at))
        .bind(sample.power_on_hours.and_then(to_stored))
        .bind(sample.temperature_c)
        .bind(sample.reallocated.and_then(to_stored))
        .bind(sample.pending.and_then(to_stored))
        .bind(sample.offline_uncorrectable.and_then(to_stored))
        .bind(sample.reported_uncorrect.and_then(to_stored))
        .bind(sample.crc_errors.and_then(to_stored))
        .bind(sample.spin_retry.and_then(to_stored))
        .bind(sample.program_erase_failures.and_then(to_stored))
        .bind(sample.media_errors.and_then(to_stored))
        .bind(sample.error_log_entries.and_then(to_stored))
        .bind(sample.unsafe_shutdowns.and_then(to_stored))
        .bind(sample.percentage_used.map(i32::from))
        .bind(sample.available_spare.map(i32::from))
        .bind(sample.bytes_written.and_then(to_stored))
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    /// The disk's checks since `since`, oldest first.
    pub async fn disk_samples(
        &self,
        disk: Uuid,
        since: OffsetDateTime,
    ) -> Result<Vec<DiskSample>, DbError> {
        let rows = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, SampleRow>(concat!(
                "SELECT ",
                sample_columns!(),
                " FROM disk_samples WHERE disk_id = $1 AND taken_at >= $2 ORDER BY taken_at"
            ))
            .bind(disk)
            .bind(DbTime::from(since))
            .fetch_all(pool)
            .await
        })?;
        Ok(rows.into_iter().map(DiskSample::from).collect())
    }

    /// Keeps one sample a day for checks before `daily_before` and none before
    /// `delete_before`; returns how many were removed.
    pub async fn thin_disk_samples(
        &self,
        daily_before: OffsetDateTime,
        delete_before: OffsetDateTime,
    ) -> Result<u64, DbError> {
        let thinned = match self.backend.writer() {
            crate::backend::Either::Postgres(pool) => sqlx::query(thin_samples!(
                "date_trunc('day', earlier.taken_at AT TIME ZONE 'UTC') = \
                 date_trunc('day', disk_samples.taken_at AT TIME ZONE 'UTC')"
            ))
            .bind(DbTime::from(daily_before))
            .execute(pool)
            .await?
            .rows_affected(),
            crate::backend::Either::Sqlite(pool) => sqlx::query(thin_samples!(
                "substr(earlier.taken_at, 1, 10) = substr(disk_samples.taken_at, 1, 10)"
            ))
            .bind(DbTime::from(daily_before))
            .execute(pool)
            .await?
            .rows_affected(),
        };
        let deleted = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM disk_samples WHERE taken_at < $1"
        )
        .bind(DbTime::from(delete_before))
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(thinned + deleted)
    }

    pub async fn save_disk_collector(&self, record: &CollectorRecord) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO disk_collector \
             (id, host, collected_at, received_at, collector_version, smartctl_version) \
             VALUES (1, $1, $2, $3, $4, $5) \
             ON CONFLICT (id) DO UPDATE SET host = EXCLUDED.host, \
             collected_at = EXCLUDED.collected_at, received_at = EXCLUDED.received_at, \
             collector_version = EXCLUDED.collector_version, \
             smartctl_version = EXCLUDED.smartctl_version"
        )
        .bind(&record.host)
        .bind(DbTime::from(record.collected_at))
        .bind(DbTime::from(record.received_at))
        .bind(&record.collector_version)
        .bind(&record.smartctl_version)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn disk_collector(&self) -> Result<Option<CollectorRecord>, DbError> {
        let record = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            CollectorRecord,
        >(
            "SELECT host, collected_at, received_at, collector_version, smartctl_version \
             FROM disk_collector WHERE id = 1"
        )
        .fetch_optional(pool)
        .await)?;
        Ok(record)
    }
}

fn to_stored(value: u64) -> Option<i64> {
    i64::try_from(value).ok()
}

fn from_stored(value: Option<i64>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value).ok())
}

fn from_stored_percent(value: Option<i32>) -> Option<u8> {
    value.and_then(|value| u8::try_from(value).ok())
}

fn role_name(role: DiskRole) -> &'static str {
    match role {
        DiskRole::Data => ROLE_DATA,
        DiskRole::Database => ROLE_DATABASE,
        DiskRole::System => ROLE_SYSTEM,
    }
}

fn roles_text(roles: &[DiskRole]) -> String {
    roles
        .iter()
        .map(|role| role_name(*role))
        .collect::<Vec<_>>()
        .join(&ROLE_SEPARATOR.to_string())
}

fn parse_roles(text: &str) -> Result<Vec<DiskRole>, DbError> {
    text.split(ROLE_SEPARATOR)
        .filter(|name| !name.is_empty())
        .map(|name| match name {
            ROLE_DATA => Ok(DiskRole::Data),
            ROLE_DATABASE => Ok(DiskRole::Database),
            ROLE_SYSTEM => Ok(DiskRole::System),
            other => Err(DbError::Unreadable(format!("unknown disk role {other:?}"))),
        })
        .collect()
}

impl TryFrom<DiskRow> for StoredDisk {
    type Error = DbError;

    fn try_from(row: DiskRow) -> Result<Self, DbError> {
        let findings = serde_json::from_str(&row.findings)
            .map_err(|err| DbError::Unreadable(format!("reading findings: {err}")))?;
        Ok(Self {
            disk: Disk {
                id: row.id,
                host: row.host,
                kind: row.kind,
                model: row.model,
                serial: row.serial,
                firmware: row.firmware,
                capacity_bytes: from_stored(row.capacity_bytes),
                roles: parse_roles(&row.roles)?,
                device: row.device,
                health: row.health,
                findings,
                reading: row.reading,
                reading_message: row.reading_message,
                power_on_hours: from_stored(row.power_on_hours),
                temperature_c: row.temperature_c,
                first_seen: row.first_seen,
                last_seen: row.last_seen,
                retired_at: row.retired_at,
            },
            identity: row.identity,
        })
    }
}

impl From<SampleRow> for DiskSample {
    fn from(row: SampleRow) -> Self {
        Self {
            taken_at: row.taken_at,
            power_on_hours: from_stored(row.power_on_hours),
            temperature_c: row.temperature_c,
            reallocated: from_stored(row.reallocated),
            pending: from_stored(row.pending),
            offline_uncorrectable: from_stored(row.offline_uncorrectable),
            reported_uncorrect: from_stored(row.reported_uncorrect),
            crc_errors: from_stored(row.crc_errors),
            spin_retry: from_stored(row.spin_retry),
            program_erase_failures: from_stored(row.program_erase_failures),
            media_errors: from_stored(row.media_errors),
            error_log_entries: from_stored(row.error_log_entries),
            unsafe_shutdowns: from_stored(row.unsafe_shutdowns),
            percentage_used: from_stored_percent(row.percentage_used),
            available_spare: from_stored_percent(row.available_spare),
            bytes_written: from_stored(row.bytes_written),
        }
    }
}

#[cfg(test)]
mod tests;
