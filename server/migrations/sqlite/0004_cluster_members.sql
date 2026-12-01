-- Promotion, fencing and switchover: see migrations/postgres/0039_cluster_members.sql.
CREATE TABLE cluster_members (
    id         BLOB PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 64),
    token_hash BLOB NOT NULL UNIQUE,
    url        TEXT,
    created_at TEXT NOT NULL CHECK (created_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE TABLE cluster_epochs (
    epoch      INTEGER PRIMARY KEY,
    member_id  BLOB NOT NULL,
    first_seq  INTEGER NOT NULL,
    started_at TEXT NOT NULL CHECK (started_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE TABLE cluster_progress (
    member_id     BLOB PRIMARY KEY,
    last_seen_at  TEXT NOT NULL CHECK (last_seen_at GLOB '????-??-??T??:??:??.??????Z'),
    applied_seq   INTEGER,
    pending_blobs INTEGER,
    version       TEXT
) STRICT;

INSERT INTO cluster_members (id, name, token_hash, created_at)
SELECT id, name, token_hash, created_at FROM cluster_peers;
INSERT INTO cluster_progress (member_id, last_seen_at, applied_seq, pending_blobs, version)
SELECT id, last_seen_at, applied_seq, pending_blobs, version FROM cluster_peers
WHERE last_seen_at IS NOT NULL;
DROP TABLE cluster_peers;

ALTER TABLE cluster_state ADD COLUMN member_id BLOB;
ALTER TABLE cluster_state ADD COLUMN url TEXT;

-- The capture triggers (generated, db/src/replication/capture.rs) refuse every change while set.
ALTER TABLE replication_position ADD COLUMN fenced INTEGER NOT NULL DEFAULT 0
    CHECK (fenced IN (0, 1));
