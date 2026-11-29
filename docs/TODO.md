# TODO

Future improvements. Each item links to its write-up in [`todo/`](todo/).

| Priority | Size | Name |
|---|---|---|
| High | M | [Sharing: group recipients, share events, token rate limit, expired-share clean-up](todo/sharing.md) |
| High | M | [Mobile feature parity: iOS device actions, sort choice, iOS breadcrumb, change password on iOS, storage usage](todo/mobile-feature-parity.md) |
| High | S | [Server clean-up: drop the old error members, a share input type, small route and test splits](todo/server-refactoring.md) |
| Medium | L | [Native Tailscale: the server and apps join a tailnet by themselves, so the server is reachable from anywhere without being public](todo/tailscale.md) |
| Medium | L | [macOS File Provider: port the iOS extension to macOS, desktop domain and session wiring, signing and notarization](todo/macos-file-provider.md) |
| Medium | L | [Windows Cloud Files: on-demand files in File Explorer (cfapi provider, vfs-core, installer, signing)](todo/windows-cloud-files.md) |
| Medium | L | [Linux on-demand files: FUSE mount of the Home tree (vfs-core, mount, writes, trash, file manager plugins)](todo/linux-on-demand-files.md) |
| Medium | L | [Protected folders: Windows and macOS security keys, iOS, Android gaps, in-folder search, e2e tests](todo/protected-folders.md) |
| Medium | L | [Object storage backends: blob journal, backend trait, S3 and Azure](todo/object-storage.md) |
| Medium | L | [Administration: groups, OIDC admin group, reset links, default quota, usage counter, sync ignore list](todo/admin-panel.md) |
| Medium | L | [Server manager: status, updates, settings schema and `config`, tenant commands, adopt](todo/server-manager.md) |
| Medium | L | [Disk health (SMART): host collector, assessment, alerts and notifications](todo/disk-health.md) |
| Medium | L | [Desktop automation: local opt-in control API for AI agents (MCP) and end-to-end tests, headless iced tests](todo/desktop-automation.md) |
| Medium | M | [Sync direction per folder on the desktop: two-way, upload only (desktop auto-upload) or download only](todo/sync-modes.md) |
| Medium | L | [Server backup: scheduled incremental backup of the server's files to an S3 bucket (Glacier), with an index and restore](todo/server-backup.md) |
| Medium | L | [Desktop backup: per-computer backup of local folders with retention and point-in-time restore](todo/desktop-backup.md) |
| Medium | M | [Mobile native file provider: Android edit, delete, rename and move; iOS Recover; sign-out warning](todo/mobile-file-provider.md) |
| Medium | M | [Multi-tenancy: tenant CLI, per-tenant storage roots and deletion, admin status scoping, operator docs](todo/multi-tenancy.md) |
| Medium | M | [Local accounts: second-factor policy, provider MFA check, 1.0.0 password-form removal](todo/local-accounts.md) |
| Medium | M | [Storage limits: optional upload limit, free-space reserve, usage on desktop and mobile](todo/storage-limits.md) |
| Low | M | [Primary and secondary instances: content-unavailable after promote, transfers in flight, log size cap, tests, failover witness](todo/replication.md) |
| Low | S | [Version check: e2e coverage, releases URL on mobile, site pin example](todo/version-check.md) |
| Low | S | [Send to device: web browser notifications and auto-download](todo/send-to-device.md) |
| Low | S | [Mobile recycle bin: Recover in iOS Files, restore to the original folder](todo/mobile-trash.md) |
| Low | S | [SQLite next to Postgres: protected-folder query cost on large trees, backups of a running server, conversion question](todo/sqlite.md) |
