CREATE TABLE share_groups (
    share_id   BLOB NOT NULL REFERENCES shares (id) ON DELETE CASCADE,
    group_id   BLOB NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    permission TEXT NOT NULL DEFAULT 'read' CHECK (permission = 'read'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    PRIMARY KEY (share_id, group_id)
) STRICT;
CREATE INDEX share_groups_group_idx ON share_groups (group_id);
