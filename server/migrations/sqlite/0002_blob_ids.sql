-- Immutable blob ids: see migrations/postgres/0037_blob_ids.sql.
ALTER TABLE nodes ADD COLUMN blob_id BLOB;
UPDATE nodes SET blob_id = id WHERE kind = 'file';
CREATE INDEX nodes_blob_idx ON nodes (blob_id);

-- SQLite cannot add a NOT NULL column without a default, so file_versions is rebuilt. No table
-- references it, so it can be dropped with foreign keys on.
CREATE TABLE file_versions_new (
    id          BLOB PRIMARY KEY,
    node_id     BLOB NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    owner_id    BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    version     INTEGER NOT NULL CHECK (version >= 1),
    size        INTEGER NOT NULL CHECK (size >= 0),
    sha256      BLOB NOT NULL,
    mime        TEXT NOT NULL,
    modified_at TEXT NOT NULL CHECK (modified_at GLOB '????-??-??T??:??:??.??????Z'),
    archived_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (archived_at GLOB '????-??-??T??:??:??.??????Z'),
    edited_on   BLOB,
    blob_id     BLOB NOT NULL,
    CONSTRAINT file_versions_unique UNIQUE (node_id, version)
) STRICT;
INSERT INTO file_versions_new
    (id, node_id, owner_id, version, size, sha256, mime, modified_at, archived_at, edited_on,
     blob_id)
SELECT id, node_id, owner_id, version, size, sha256, mime, modified_at, archived_at, edited_on, id
FROM file_versions;
DROP TABLE file_versions;
ALTER TABLE file_versions_new RENAME TO file_versions;
CREATE INDEX file_versions_owner_idx ON file_versions (owner_id);
CREATE INDEX file_versions_owner_sha256_idx ON file_versions (owner_id, sha256);
CREATE INDEX file_versions_blob_idx ON file_versions (blob_id);
