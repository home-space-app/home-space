-- Primary and secondary instances (docs/todo/replication.md). All tables here are local to each
-- instance: they are never replicated themselves.

-- Every committed change of a replicated table, in commit order. Written by the capture
-- triggers that `cluster init` installs (db/src/replication/capture.rs); a standalone server has
-- no triggers and writes nothing here.
CREATE TABLE replication_log (
    seq        BIGINT PRIMARY KEY,
    epoch      BIGINT NOT NULL,
    -- Entries with the same tx_id next to each other were written by one transaction and are
    -- applied together.
    tx_id      BIGINT NOT NULL,
    table_name TEXT NOT NULL,
    op         TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    -- The row as written, or as it was before a delete (a secondary may have lost it to a
    -- cascade already, and still needs its owner and blob).
    row_data   JSONB NOT NULL,
    -- The blob the row points at, so a secondary fetches it after an upsert and can remove it
    -- after a delete.
    blob_id    UUID,
    created_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX replication_log_created_at ON replication_log (created_at);

-- The last seq handed out and the current epoch. One row, present once the cluster is set up;
-- the capture triggers update it, which also orders concurrent commits.
CREATE TABLE replication_position (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    seq   BIGINT NOT NULL,
    epoch BIGINT NOT NULL,
    -- SQLite marks each write transaction with its own number; unused on Postgres.
    tx    BIGINT NOT NULL
);

-- This instance's place in the cluster. No row means standalone.
CREATE TABLE cluster_state (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    instance_id   UUID NOT NULL,
    name          TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    role          TEXT NOT NULL CHECK (role IN ('primary', 'secondary')),
    epoch         BIGINT NOT NULL,
    -- A secondary's primary, and the token it signs in with.
    primary_url   TEXT,
    token         TEXT,
    -- The last seq a secondary applied; NULL until its first snapshot is loaded.
    applied_seq   BIGINT,
    pending_blobs BIGINT NOT NULL DEFAULT 0,
    last_contact  TIMESTAMPTZ,
    last_error    TEXT,
    CHECK ((role = 'secondary') = (primary_url IS NOT NULL AND token IS NOT NULL))
);

-- The secondaries a primary serves.
CREATE TABLE cluster_peers (
    id            UUID PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 64),
    token_hash    BYTEA NOT NULL UNIQUE,
    created_at    TIMESTAMPTZ NOT NULL,
    last_seen_at  TIMESTAMPTZ,
    applied_seq   BIGINT,
    pending_blobs BIGINT,
    version       TEXT
);

-- A secondary applies the primary's rows as they are, including node_changes with their seqs
-- and nodes.edited_on, so the journal and editor triggers stay out of the way while it does.
CREATE OR REPLACE FUNCTION record_node_change() RETURNS trigger AS $$
DECLARE
    changed nodes%ROWTYPE;
BEGIN
    IF current_setting('homespace.replicating', true) = 'on' THEN
        RETURN NULL;
    END IF;
    IF TG_OP = 'DELETE' THEN
        changed := OLD;
    ELSE
        changed := NEW;
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(changed.owner_id::text, 0));
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (
        changed.owner_id,
        changed.id,
        NULLIF(current_setting('homespace.device_id', true), '')::uuid
    );
    RETURN NULL;
END
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION record_node_editor() RETURNS trigger AS $$
BEGIN
    IF current_setting('homespace.replicating', true) = 'on' THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'INSERT' OR NEW.sha256 IS DISTINCT FROM OLD.sha256 THEN
        NEW.edited_on := NULLIF(current_setting('homespace.device_id', true), '')::uuid;
    END IF;
    RETURN NEW;
END
$$ LANGUAGE plpgsql;

-- Captures a row change into replication_log at commit (the triggers are deferred). Taking the
-- row lock on replication_position orders the commits: a second writer waits here until the
-- first has committed, so seqs are gapless and in commit order.
CREATE FUNCTION replication_capture() RETURNS trigger AS $$
DECLARE
    position replication_position%ROWTYPE;
    captured JSONB;
BEGIN
    IF current_setting('homespace.replicating', true) = 'on' THEN
        RETURN NULL;
    END IF;
    UPDATE replication_position SET seq = seq + 1 WHERE id = 1 RETURNING * INTO position;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    IF TG_OP = 'DELETE' THEN
        captured := to_jsonb(OLD);
    ELSE
        captured := to_jsonb(NEW);
    END IF;
    INSERT INTO replication_log
        (seq, epoch, tx_id, table_name, op, row_data, blob_id, created_at)
    VALUES (
        position.seq,
        position.epoch,
        txid_current(),
        TG_TABLE_NAME,
        CASE WHEN TG_OP = 'DELETE' THEN 'delete' ELSE 'upsert' END,
        captured,
        (captured ->> 'blob_id')::uuid,
        now()
    );
    RETURN NULL;
END
$$ LANGUAGE plpgsql;
