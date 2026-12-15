CREATE TABLE device_viewer_groups (
    owner_id  BLOB NOT NULL,
    device_id BLOB NOT NULL,
    group_id  BLOB NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    PRIMARY KEY (owner_id, device_id, group_id),
    FOREIGN KEY (owner_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX device_viewer_groups_group_idx ON device_viewer_groups (group_id);
