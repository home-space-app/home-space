macro_rules! share_columns {
    () => {
        concat!(
            "s.id, s.owner_id, u.username AS owner_name, l.token, l.password_hash, \
             l.password_version, l.permission, s.expires_at, s.created_at, \
             (SELECT count(*) FROM share_items si JOIN nodes n ON n.id = si.node_id \
              WHERE si.share_id = s.id AND ",
            visible!("n"),
            ") AS item_count FROM shares s JOIN share_links l ON l.share_id = s.id \
             JOIN users u ON u.id = s.owner_id"
        )
    };
}

macro_rules! owned_columns {
    () => {
        "s.id, l.token, l.password_hash IS NOT NULL AS has_password, \
         COALESCE(l.permission, 'read') AS permission, s.expires_at, s.created_at \
         FROM shares s LEFT JOIN share_links l ON l.share_id = s.id"
    };
}

macro_rules! received_columns {
    () => {
        "s.id, s.owner_id, u.username AS owner_name, s.expires_at, r.shared_at \
         FROM (SELECT share_id, min(created_at) AS shared_at FROM ( \
                   SELECT su.share_id, su.created_at FROM share_users su WHERE su.user_id = $1 \
                   UNION ALL \
                   SELECT sg.share_id, sg.created_at FROM share_groups sg \
                   JOIN group_members m ON m.group_id = sg.group_id WHERE m.user_id = $1 \
               ) reached GROUP BY share_id) r \
         JOIN shares s ON s.id = r.share_id AND s.owner_id <> $1 \
         JOIN users u ON u.id = s.owner_id"
    };
}

macro_rules! item_columns {
    () => {
        "n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, n.mime, n.version, \
         n.created_at, n.updated_at, n.edited_on, n.blob_id"
    };
}

macro_rules! each_id {
    (postgres, $param:literal) => {
        concat!("unnest(", $param, "::uuid[])")
    };
    (sqlite, $param:literal) => {
        concat!("unhex(value) FROM json_each(", $param, ") WHERE true")
    };
}

macro_rules! same_tenant_recipients {
    ($backend:ident) => {
        concat!(
            "SELECT count(*) FROM users r JOIN users o ON o.tenant_id = r.tenant_id \
             WHERE o.id = $1 AND r.id ",
            in_ids!($backend, "$2"),
            " AND r.id <> $1"
        )
    };
}

macro_rules! same_tenant_groups {
    ($backend:ident) => {
        concat!(
            "SELECT count(*) FROM groups g JOIN users o ON o.tenant_id = g.tenant_id \
             WHERE o.id = $1 AND g.id ",
            in_ids!($backend, "$2")
        )
    };
}

macro_rules! add_share_groups {
    ($backend:ident) => {
        concat!(
            "INSERT INTO share_groups (share_id, group_id) SELECT $1, ",
            each_id!($backend, "$2"),
            " ON CONFLICT DO NOTHING"
        )
    };
}

macro_rules! add_share_users {
    ($backend:ident) => {
        concat!(
            "INSERT INTO share_users (share_id, user_id) SELECT $1, ",
            each_id!($backend, "$2"),
            " ON CONFLICT DO NOTHING"
        )
    };
}

macro_rules! shareable_nodes {
    ($backend:ident) => {
        concat!(
            "SELECT count(*) FROM nodes WHERE owner_id = $1 AND id ",
            in_ids!($backend, "$2"),
            " AND ",
            visible!("nodes"),
            " AND ",
            unprotected!($backend, "nodes"),
            " AND NOT EXISTS (SELECT 1 FROM protected_folders p WHERE p.node_id = nodes.id)"
        )
    };
}

macro_rules! add_share_items {
    ($backend:ident) => {
        concat!(
            "INSERT INTO share_items (share_id, node_id) SELECT $1, ",
            each_id!($backend, "$2")
        )
    };
}

macro_rules! share_recipients {
    ($backend:ident) => {
        concat!(
            "SELECT su.share_id, su.user_id, u.username, su.permission, su.created_at \
             FROM share_users su JOIN users u ON u.id = su.user_id \
             WHERE su.share_id ",
            in_ids!($backend, "$1"),
            " ORDER BY ",
            name_order!("u.username")
        )
    };
}

macro_rules! share_groups {
    ($backend:ident) => {
        concat!(
            "SELECT sg.share_id, sg.group_id, g.name, sg.permission, sg.created_at \
             FROM share_groups sg JOIN groups g ON g.id = sg.group_id \
             WHERE sg.share_id ",
            in_ids!($backend, "$1"),
            " ORDER BY ",
            name_order!("g.name")
        )
    };
}

macro_rules! share_items {
    ($backend:ident) => {
        concat!(
            "SELECT si.share_id, ",
            item_columns!(),
            " FROM share_items si JOIN nodes n ON n.id = si.node_id \
             WHERE si.share_id ",
            in_ids!($backend, "$1"),
            " AND ",
            visible!("n"),
            " ORDER BY n.kind = 'file', ",
            name_order!("n.name")
        )
    };
}

macro_rules! remove_other_share_users {
    ($backend:ident) => {
        concat!(
            "DELETE FROM share_users WHERE share_id = $1 AND NOT (user_id ",
            in_ids!($backend, "$2"),
            ")"
        )
    };
}

macro_rules! remove_other_share_groups {
    ($backend:ident) => {
        concat!(
            "DELETE FROM share_groups WHERE share_id = $1 AND NOT (group_id ",
            in_ids!($backend, "$2"),
            ")"
        )
    };
}

macro_rules! reachable_in_share {
    ($backend:ident) => {
        concat!(
            "WITH RECURSIVE chain AS ( \
                 SELECT n.id, n.parent_id, 0 AS depth FROM nodes n \
                 WHERE n.id = $2 AND n.owner_id = $3 AND ",
            visible!("n"),
            " AND ",
            unprotected!($backend, "n"),
            " AND NOT EXISTS (SELECT 1 FROM protected_folders p WHERE p.node_id = n.id) \
                 UNION ALL \
                 SELECT p.id, p.parent_id, c.depth + 1 FROM nodes p \
                 JOIN chain c ON p.id = c.parent_id \
                 WHERE p.owner_id = $3 AND c.depth < $4 AND ",
            visible!("p"),
            " AND NOT EXISTS (SELECT 1 FROM share_items si \
                               WHERE si.share_id = $1 AND si.node_id = c.id) \
             ) \
             SELECT EXISTS (SELECT 1 FROM chain c \
                            JOIN share_items si ON si.node_id = c.id AND si.share_id = $1)"
        )
    };
}
