CREATE TABLE device_viewer_groups (
    owner_id  UUID NOT NULL,
    device_id UUID NOT NULL,
    group_id  UUID NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    PRIMARY KEY (owner_id, device_id, group_id),
    FOREIGN KEY (owner_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE
);
CREATE INDEX device_viewer_groups_group_idx ON device_viewer_groups (group_id);
