-- Primary and secondary instances: see migrations/postgres/0038_replication.sql.
CREATE TABLE replication_log (
    seq        INTEGER PRIMARY KEY,
    epoch      INTEGER NOT NULL,
    tx_id      INTEGER NOT NULL,
    table_name TEXT NOT NULL,
    op         TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    row_data   TEXT NOT NULL CHECK (json_valid(row_data)),
    blob_id    BLOB,
    created_at TEXT NOT NULL CHECK (created_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;
CREATE INDEX replication_log_created_at ON replication_log (created_at);

CREATE TABLE replication_position (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    seq   INTEGER NOT NULL,
    epoch INTEGER NOT NULL,
    -- Bumped by every write transaction that begins through `Tx` (see backend.rs), so entries of
    -- one transaction share a tx_id. A statement outside such a transaction keeps the previous
    -- number and is applied together with the transaction before it, which is also safe.
    tx    INTEGER NOT NULL
) STRICT;

CREATE TABLE cluster_state (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    instance_id   BLOB NOT NULL,
    name          TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    role          TEXT NOT NULL CHECK (role IN ('primary', 'secondary')),
    epoch         INTEGER NOT NULL,
    primary_url   TEXT,
    token         TEXT,
    applied_seq   INTEGER,
    pending_blobs INTEGER NOT NULL DEFAULT 0,
    last_contact  TEXT CHECK (last_contact GLOB '????-??-??T??:??:??.??????Z'),
    last_error    TEXT,
    CHECK ((role = 'secondary') = (primary_url IS NOT NULL AND token IS NOT NULL))
) STRICT;

CREATE TABLE cluster_peers (
    id            BLOB PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 64),
    token_hash    BLOB NOT NULL UNIQUE,
    created_at    TEXT NOT NULL CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    last_seen_at  TEXT CHECK (last_seen_at GLOB '????-??-??T??:??:??.??????Z'),
    applied_seq   INTEGER,
    pending_blobs INTEGER,
    version       TEXT
) STRICT;

-- While a secondary applies the primary's rows, the journal triggers stay out of the way.
ALTER TABLE change_device ADD COLUMN replicating INTEGER NOT NULL DEFAULT 0
    CHECK (replicating IN (0, 1));

DROP TRIGGER nodes_record_created;
DROP TRIGGER nodes_record_deleted;
DROP TRIGGER nodes_record_updated;

CREATE TRIGGER nodes_record_created AFTER INSERT ON nodes
WHEN (SELECT replicating FROM change_device) = 0
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (NEW.owner_id, NEW.id, (SELECT device_id FROM change_device));
END;

CREATE TRIGGER nodes_record_deleted AFTER DELETE ON nodes
WHEN (SELECT replicating FROM change_device) = 0
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (OLD.owner_id, OLD.id, (SELECT device_id FROM change_device));
END;

CREATE TRIGGER nodes_record_updated AFTER UPDATE ON nodes
WHEN (SELECT replicating FROM change_device) = 0 AND (
    OLD.id IS NOT NEW.id OR OLD.owner_id IS NOT NEW.owner_id
    OR OLD.parent_id IS NOT NEW.parent_id OR OLD.kind IS NOT NEW.kind
    OR OLD.name IS NOT NEW.name OR OLD.size IS NOT NEW.size OR OLD.sha256 IS NOT NEW.sha256
    OR OLD.mime IS NOT NEW.mime OR OLD.created_at IS NOT NEW.created_at
    OR OLD.updated_at IS NOT NEW.updated_at OR OLD.version IS NOT NEW.version
    OR OLD.trashed_at IS NOT NEW.trashed_at OR OLD.edited_on IS NOT NEW.edited_on
    OR OLD.blob_id IS NOT NEW.blob_id)
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (NEW.owner_id, NEW.id, (SELECT device_id FROM change_device));
END;
