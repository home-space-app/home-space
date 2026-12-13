-- Disk health: see migrations/postgres/0040_disk_health.sql.
CREATE TABLE disks (
    id              BLOB PRIMARY KEY,
    identity        TEXT NOT NULL UNIQUE,
    host            TEXT NOT NULL,
    kind            TEXT NOT NULL,
    model           TEXT,
    serial          TEXT,
    firmware        TEXT,
    capacity_bytes  INTEGER,
    roles           TEXT NOT NULL,
    device          TEXT,
    health          TEXT NOT NULL,
    findings        TEXT NOT NULL,
    reading         TEXT NOT NULL,
    reading_message TEXT,
    power_on_hours  INTEGER,
    temperature_c   INTEGER,
    last_report     TEXT,
    first_seen      TEXT NOT NULL CHECK (first_seen GLOB '????-??-??T??:??:??.??????Z'),
    last_seen       TEXT NOT NULL CHECK (last_seen GLOB '????-??-??T??:??:??.??????Z'),
    retired_at      TEXT CHECK (retired_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE TABLE disk_samples (
    disk_id                BLOB NOT NULL REFERENCES disks (id) ON DELETE CASCADE,
    taken_at               TEXT NOT NULL CHECK (taken_at GLOB '????-??-??T??:??:??.??????Z'),
    power_on_hours         INTEGER,
    temperature_c          INTEGER,
    reallocated            INTEGER,
    pending                INTEGER,
    offline_uncorrectable  INTEGER,
    reported_uncorrect     INTEGER,
    crc_errors             INTEGER,
    spin_retry             INTEGER,
    program_erase_failures INTEGER,
    media_errors           INTEGER,
    error_log_entries      INTEGER,
    unsafe_shutdowns       INTEGER,
    percentage_used        INTEGER,
    available_spare        INTEGER,
    bytes_written          INTEGER,
    PRIMARY KEY (disk_id, taken_at)
) STRICT;

CREATE TABLE disk_collector (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    host              TEXT NOT NULL,
    collected_at      TEXT NOT NULL CHECK (collected_at GLOB '????-??-??T??:??:??.??????Z'),
    received_at       TEXT NOT NULL CHECK (received_at GLOB '????-??-??T??:??:??.??????Z'),
    collector_version TEXT NOT NULL,
    smartctl_version  TEXT
) STRICT;

CREATE TABLE server_alerts (
    id              BLOB PRIMARY KEY,
    kind            TEXT NOT NULL,
    subject         TEXT NOT NULL,
    level           TEXT NOT NULL,
    message         TEXT NOT NULL,
    first_seen      TEXT NOT NULL CHECK (first_seen GLOB '????-??-??T??:??:??.??????Z'),
    last_seen       TEXT NOT NULL CHECK (last_seen GLOB '????-??-??T??:??:??.??????Z'),
    last_notified   TEXT CHECK (last_notified GLOB '????-??-??T??:??:??.??????Z'),
    acknowledged_by BLOB REFERENCES users (id) ON DELETE SET NULL,
    acknowledged_at TEXT CHECK (acknowledged_at GLOB '????-??-??T??:??:??.??????Z'),
    resolved_at     TEXT CHECK (resolved_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE UNIQUE INDEX server_alerts_open ON server_alerts (kind, subject) WHERE resolved_at IS NULL;
