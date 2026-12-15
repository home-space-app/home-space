//! Which tables a secondary copies. Every table of the schema is in exactly one of the two lists;
//! `every_table_is_replicated_or_local` fails when a migration adds a table to neither.

/// Copied to every secondary, row by row, through the replication log.
pub(crate) const REPLICATED: &[&str] = &[
    "tenants",
    "tenant_domains",
    "users",
    "user_identities",
    "nodes",
    "user_folders",
    "trash_entries",
    "node_properties",
    "file_versions",
    "node_changes",
    "node_changes_pruned",
    "devices",
    "device_viewers",
    "sessions",
    "refresh_tokens",
    "user_totp",
    "user_recovery_codes",
    "user_webauthn",
    "groups",
    "group_members",
    "device_viewer_groups",
    "secrets_key_checks",
    "shares",
    "share_items",
    "share_links",
    "share_users",
    "share_groups",
    "transfers",
    "transfer_items",
    "vaults",
    "vault_unlockers",
    "protected_folders",
    // The cluster itself: who is in it and its promotions, so a new primary knows both.
    "cluster_members",
    "cluster_epochs",
];

/// Kept by each instance for itself.
#[cfg(test)]
pub(crate) const LOCAL: &[&str] = &[
    // The replication machinery.
    "replication_log",
    "replication_position",
    "cluster_state",
    "cluster_progress",
    // Each instance indexes its own copy.
    "search_entries",
    "search_fts",
    // Throttling is per instance.
    "login_attempts",
    // Sign-in ceremonies in flight: they last minutes and are tied to the instance that began
    // them.
    "oidc_pending",
    "pending_logins",
    "webauthn_ceremonies",
    "login_codes",
    "browser_logins",
    // Resumable uploads point at partial files on this instance's disk.
    "uploads",
    // Each instance checks the disks of its own host and keeps their alerts.
    "disks",
    "disk_samples",
    "disk_collector",
    "server_alerts",
    // Backend bookkeeping.
    "change_device",
    "_sqlx_migrations",
    "sqlite_sequence",
];

#[cfg(test)]
pub(crate) fn is_local(table: &str) -> bool {
    LOCAL.contains(&table)
        // FTS5 keeps its index in shadow tables named after the virtual table.
        || table.starts_with("search_fts_")
}
