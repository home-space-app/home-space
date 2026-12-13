-- Immutable blob ids (docs/todo/object-storage.md, step 1; docs/todo/replication.md, phase 0).
-- Content is stored at blobs/<owner>/<blob_id> and never renamed: replacing a file's content or
-- archiving a version only changes which row points at which blob. Existing files keep their
-- path (blob_id = id); version files move from versions/<owner>/<id> into blobs/<owner>/<id> when
-- the server starts.
--
-- The backfill runs with the triggers on nodes disabled: the change journal's triggers are
-- deferred, and the events they would queue make Postgres refuse the ALTER TABLE that follows.
-- Clients have nothing to catch up on either, since blob_id is not part of what they see.
ALTER TABLE nodes ADD COLUMN blob_id UUID;
ALTER TABLE nodes DISABLE TRIGGER USER;
UPDATE nodes SET blob_id = id WHERE kind = 'file';
ALTER TABLE nodes ENABLE TRIGGER USER;
ALTER TABLE nodes ADD CONSTRAINT nodes_blob_kind CHECK ((kind = 'file') = (blob_id IS NOT NULL));
CREATE INDEX nodes_blob_idx ON nodes (blob_id);

ALTER TABLE file_versions ADD COLUMN blob_id UUID;
UPDATE file_versions SET blob_id = id;
ALTER TABLE file_versions ALTER COLUMN blob_id SET NOT NULL;
CREATE INDEX file_versions_blob_idx ON file_versions (blob_id);
