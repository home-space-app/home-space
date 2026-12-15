-- User groups that administrators manage (docs/todo/admin-panel.md). A group belongs to one
-- tenant; the composite foreign keys keep a member in the same tenant as the group.

CREATE TABLE groups (
    id         UUID PRIMARY KEY,
    tenant_id  INTEGER NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name       TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT groups_tenant_name UNIQUE (tenant_id, name),
    UNIQUE (tenant_id, id)
);

-- Deleting a group or a user removes their memberships.
CREATE TABLE group_members (
    tenant_id INTEGER NOT NULL,
    group_id  UUID NOT NULL,
    user_id   UUID NOT NULL,
    PRIMARY KEY (group_id, user_id),
    FOREIGN KEY (tenant_id, group_id) REFERENCES groups (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX group_members_user_idx ON group_members (user_id);
