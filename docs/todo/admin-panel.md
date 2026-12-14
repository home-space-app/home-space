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

Done on the desktop, per user and per computer: **Settings → This computer → Ignored files**
edits `.gitignore`-style rules (`clients/sync-core/src/ignore.rs`), kept in the user's sync
database (`meta.ignore_rules`). Until the user saves rules of their own they follow the built-in
`DEFAULT_IGNORE_RULES`, so new defaults in later versions reach them; once they save their own
list, later defaults no longer change it. `*.part` (the sync's own partial downloads) is always
ignored. A synced file or folder that a new rule matches is forgotten and left as it is on both
sides.

Still open for the admin panel:

- A server-side default list that admins edit, served by `GET /sync/ignore` and replaced by
  `PUT /admin/sync/ignore`, used instead of the built-in defaults by users without rules of their
  own. It needs a feature in `shared/protocol/src/features.rs`; clients fall back on the
  built-in list on older servers.

## Order

Groups come before or together with group recipients in `sharing.md`.

## Open questions

- Password reset by e-mail? There is no mailer today, so the admin copies a one-time link
  instead.
- Should admins be able to see storage per user broken down by folder, or only totals?
- Audit log of admin actions?
