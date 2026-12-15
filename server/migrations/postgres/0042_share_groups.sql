CREATE TABLE share_groups (
    share_id   UUID NOT NULL REFERENCES shares (id) ON DELETE CASCADE,
    group_id   UUID NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    permission TEXT NOT NULL DEFAULT 'read' CHECK (permission IN ('read')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (share_id, group_id)
);
CREATE INDEX share_groups_group_idx ON share_groups (group_id);
