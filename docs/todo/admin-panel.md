# Administration panel: what is left

Administration exists on the web only (`clients/web/src/pages/admin.rs`, `admin_users.rs`): admins
(`users.is_admin`) manage accounts through `/admin/users` (create, set admin, disable, quota, set a
password, delayed deletion), and quotas are enforced (507 `quota_exceeded`). `AccountService` in
`server/crates/accounts` holds the rules. What follows is not built yet.

## Admin role from the identity provider

- `HOMESPACE_OIDC_ADMIN_GROUP`: members of this provider group are made admins on sign-in
  (re-checked at every sign-in). The groups claim is already read for
  `HOMESPACE_OIDC_REQUIRED_GROUP` (`HOMESPACE_OIDC_GROUPS_CLAIM`).

## Users

- `PATCH /admin/users/{id}` can't rename a user yet (`UpdateAccount` has `is_admin`, `disabled` and
  `quota_bytes`). Renaming applies to local (password) users only; OIDC users are managed at the
  provider.
- Creating a user and resetting a password always take a password (`CreateAccount`,
  `PUT /admin/users/{id}/password`). Add a one-time reset link as the alternative, which the admin
  copies to the user.

## Quotas

- `HOMESPACE_DEFAULT_QUOTA_BYTES` for new users.
- Usage (current files + versions + recycle bin) is summed per request (`db/src/storage.rs`).
  Keep it in one per-user usage counter instead, which `GET /storage` and the admin list read too.
- Clients show "used / quota" instead of "used / disk free" when a quota is set. `GET /storage`
  (`protocol::Storage`) does not return the user's quota yet, so the web sidebar and settings
  show disk free only.

## Groups

```sql
CREATE TABLE groups (
    id         UUID PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE TABLE group_members (
    group_id UUID NOT NULL REFERENCES groups (id) ON DELETE CASCADE,
    user_id  UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    PRIMARY KEY (group_id, user_id)
);
```

- `GET/POST /admin/groups`, `PATCH/DELETE /admin/groups/{id}`, `PUT/DELETE
  /admin/groups/{id}/members/{user_id}`.
- `GET /admin/users` lists each user's groups.
- The share dialog's recipient picker needs groups too (`sharing.md`). Today it lists users from
  `GET /users`. Extend that, or add `GET /directory?q=`, to return users and groups by name, ids
  and names only.
- Optionally sync membership from the OIDC groups claim into groups marked `source = 'oidc'`,
  which then cannot be edited by hand.
- Web UI: a Groups tab next to Users in Administration, with a list and member editing.

## Desktop sync ignore list

The desktop client skips some names when it syncs (`IGNORED_NAMES`, `IGNORED_PREFIXES` and
`IGNORED_SUFFIXES` in `clients/sync-core/src/scan.rs`, applied by `is_ignored`). The list is
hard-coded, so changing it means a new client build.

- Make it a server-side setting that admins edit in the panel: exact names, prefixes and
  suffixes (later maybe glob patterns), with the current built-in list as the default.
- `GET /sync/ignore` (any signed-in user) returns the list; `PUT /admin/sync/ignore` replaces it.
  Clients fetch it at sign-in and on a sync pass, and fall back to the built-in list when the
  server is unreachable or too old to have the endpoint.
- Decide what happens to files that are already synced and then match a new rule: leave them
  as they are on both sides, and only stop treating new matches as changes.
- Optionally let a user add their own patterns on top, in the desktop app's settings.

## Order

Groups come before or together with group recipients in `sharing.md`.

## Open questions

- Password reset by e-mail? There is no mailer today, so the admin copies a one-time link
  instead.
- Should admins be able to see storage per user broken down by folder, or only totals?
- Audit log of admin actions?
