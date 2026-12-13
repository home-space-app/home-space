-- Disk health (docs/todo/disk-health.md). Local to each instance: the disks belong to its host,
-- and each instance reads the reports of its own collector.

CREATE TABLE disks (
    id              UUID PRIMARY KEY,
    -- wwn:…, serial:model:serial or device:/dev/… (disk_health::identity).
    identity        TEXT NOT NULL UNIQUE,
    host            TEXT NOT NULL,
    kind            TEXT NOT NULL,
    model           TEXT,
    serial          TEXT,
    firmware        TEXT,
    capacity_bytes  BIGINT,
    -- Comma-separated: data,database,system.
    roles           TEXT NOT NULL,
    -- The last device path, for display only.
    device          TEXT,
    health          TEXT NOT NULL,
    -- JSON array of findings.
    findings        TEXT NOT NULL,
    reading         TEXT NOT NULL,
    reading_message TEXT,
    power_on_hours  BIGINT,
    temperature_c   INTEGER,
    -- smartctl's JSON of the latest check that had data.
    last_report     TEXT,
    first_seen      TIMESTAMPTZ NOT NULL,
    last_seen       TIMESTAMPTZ NOT NULL,
    retired_at      TIMESTAMPTZ
);

CREATE TABLE disk_samples (
    disk_id                UUID NOT NULL REFERENCES disks (id) ON DELETE CASCADE,
    taken_at               TIMESTAMPTZ NOT NULL,
    power_on_hours         BIGINT,
    temperature_c          INTEGER,
    reallocated            BIGINT,
    pending                BIGINT,
    offline_uncorrectable  BIGINT,
    reported_uncorrect     BIGINT,
    crc_errors             BIGINT,
    spin_retry             BIGINT,
    program_erase_failures BIGINT,
    media_errors           BIGINT,
    error_log_entries      BIGINT,
    unsafe_shutdowns       BIGINT,
    percentage_used        INTEGER,
    available_spare        INTEGER,
    bytes_written          BIGINT,
    PRIMARY KEY (disk_id, taken_at)
);

-- The collector's last report.
CREATE TABLE disk_collector (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    host              TEXT NOT NULL,
    collected_at      TIMESTAMPTZ NOT NULL,
    received_at       TIMESTAMPTZ NOT NULL,
    collector_version TEXT NOT NULL,
    smartctl_version  TEXT
);

-- Server-wide alerts for the operator's administrators. Generic on purpose: backups and
-- replication can raise alerts through the same path later.
CREATE TABLE server_alerts (
    id              UUID PRIMARY KEY,
    kind            TEXT NOT NULL,
    -- A disk's id, or 'collector'.
    subject         TEXT NOT NULL,
    level           TEXT NOT NULL,
    message         TEXT NOT NULL,
    first_seen      TIMESTAMPTZ NOT NULL,
    last_seen       TIMESTAMPTZ NOT NULL,
    last_notified   TIMESTAMPTZ,
    acknowledged_by UUID REFERENCES users (id) ON DELETE SET NULL,
    acknowledged_at TIMESTAMPTZ,
    resolved_at     TIMESTAMPTZ
);

CREATE UNIQUE INDEX server_alerts_open ON server_alerts (kind, subject) WHERE resolved_at IS NULL;
