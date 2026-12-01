-- Promotion, fencing and switchover (docs/todo/replication.md, phase 3).

-- Every instance of the cluster, the primary included. Replicated, so whichever instance is
-- primary knows every token: a secondary keeps its token after a promotion, and each instance
-- can ask the others for their epoch.
CREATE TABLE cluster_members (
    id         UUID PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 64),
    token_hash BYTEA NOT NULL UNIQUE,
    -- Where the other instances reach it; a secondary says so when it signs in.
    url        TEXT,
    created_at TIMESTAMPTZ NOT NULL
);

-- The history of promotions. Replicated: an old primary that comes back compares its own log
-- with where the next epoch began.
CREATE TABLE cluster_epochs (
    epoch      BIGINT PRIMARY KEY,
    member_id  UUID NOT NULL,
    -- The first seq this epoch's primary wrote.
    first_seq  BIGINT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL
);

-- How far each secondary got, as its primary sees it. Local: it changes with every request.
CREATE TABLE cluster_progress (
    member_id     UUID PRIMARY KEY,
    last_seen_at  TIMESTAMPTZ NOT NULL,
    applied_seq   BIGINT,
    pending_blobs BIGINT,
    version       TEXT
);

INSERT INTO cluster_members (id, name, token_hash, created_at)
SELECT id, name, token_hash, created_at FROM cluster_peers;
INSERT INTO cluster_progress (member_id, last_seen_at, applied_seq, pending_blobs, version)
SELECT id, last_seen_at, applied_seq, pending_blobs, version FROM cluster_peers
WHERE last_seen_at IS NOT NULL;
DROP TABLE cluster_peers;

-- This instance's own member row and address.
ALTER TABLE cluster_state ADD COLUMN member_id UUID;
ALTER TABLE cluster_state ADD COLUMN url TEXT;

-- A fenced primary commits no more changes to a replicated table: the capture refuses them.
-- Set for a switchover, or when another instance has a higher epoch.
ALTER TABLE replication_position ADD COLUMN fenced BOOLEAN NOT NULL DEFAULT false;

CREATE OR REPLACE FUNCTION replication_capture() RETURNS trigger AS $$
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
    IF position.fenced THEN
        RAISE EXCEPTION 'this instance is fenced: it is no longer the primary'
            USING ERRCODE = 'read_only_sql_transaction';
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
