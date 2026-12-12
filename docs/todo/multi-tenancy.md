# Multi-tenancy

## Problem

One installation serves several **tenants**, each reached on its own domain
(`files.example.com`, `cloud.other.org`), with its own users, its own signing key and its own
identity provider, and with no way for anything of one tenant to be seen from another. Existing
installs are tenant 1 and keep working without any configuration change.

The schema (`tenants`, `tenant_domains`, `tenant_id` on `users`, `user_identities`,
`login_attempts` and `oidc_pending`), the per-tenant settings (`TenantSecrets`/`EnvSecrets` in
`server/crates/app/src/tenants.rs`), routing by `Host` with `HOMESPACE_TENANT_MODE`, the `tid`
claim in every token, the tenant-scoped cross-user queries and `--tenant` on `homespace-ctl user`
and `secrets` are in place. What is left is managing tenants, their storage and deletion, the
operator docs, and the optional second phase.

Not in scope: per-tenant branding, per-tenant server limits (upload size, TTLs), a web UI for
managing tenants, moving a user between tenants.

## CLI

Tenants and domains can only be added by hand in the database today. `homespace-ctl` gains:

```
homespace-ctl tenant add <domain> [--name <name>]      # prints the new id and the variables to set
homespace-ctl tenant list                              # id, name, domains, state, user count
homespace-ctl tenant rename <id> <name>
homespace-ctl tenant domain add <id> <domain> [--primary]
homespace-ctl tenant domain primary <id> <domain>
homespace-ctl tenant domain remove <id> <domain>       # refuses the primary
homespace-ctl tenant disable|enable <id>
homespace-ctl tenant delete <id> [--now]               # marks users and tenant for deletion
```

**Changes need a restart.** The tenant registry is built once at start-up and secrets live in
the environment, which a running process can't re-read. The CLI prints "restart the server to
apply". A reload (`SIGHUP`, or Postgres `LISTEN tenants_changed` for the domain table) can come
later; secrets would need the vault to change without a restart anyway.

**Renaming a domain is "add a new primary, keep the old one as an alias"**, never an in-place
update. A domain is baked into more than the display name:

- the OIDC callback URL registered at the IdP (the new one must be registered first);
- the WebAuthn relying party id of passkeys and security keys: a changed domain breaks passkey
  sign-in on the web and protected-folder unlocking in the web client. Native clients pass the
  stored RP id (`user_webauthn.rp_id`) over CTAP2 and keep working;
- share links already sent around;
- the server URL saved in every desktop and mobile client.

## Administration

`users.is_admin` is already a tenant administrator: the account endpoints under `/admin` are
scoped to the request's tenant. `/admin/status` still shows every tenant's admins the
server-wide facts (storage root path, disk space, database version and size, configuration
summary); only the Cluster card is limited to tenant 1. For tenants other than 1, hide them (or
show only the tenant's usage). For tenant 1 keep them, so a single-tenant install looks the same
as today.

## File storage

Paths are made of UUIDs only, so tenants can't reach each other's files through them, and
**no file has to move**. For new tenants, a prefix still helps the operator:

- `BlobStore` (`server/crates/files/src/store.rs`) gets a per-tenant root: tenant 1 keeps
  `<root>/blobs/...` as it is, tenant *n* uses `<root>/tenants/<n>/blobs/...`. `tmp`,
  `uploads` and `transfers` stay shared: they are keyed by random ids and short-lived.
- That makes "how much does tenant 3 use", backing up or exporting one tenant, and deleting a
  tenant a directory operation.
- A transfer between two users is always within one tenant, so `link_into_transfer` never
  crosses tenant roots.

`FileService` takes the owner's tenant along with the owner id, so the store picks the root
without a lookup.

## Deleting a tenant

`tenants.delete_at` and `disabled_at` exist, and a tenant with either set is not served, but
nothing deletes it. Deleting reuses the user-deletion job (`delete_users` in
`server/crates/app/src/jobs.rs`): mark the tenant, mark its users with `delete_at`, let the job
remove each user and their files, then delete the empty tenant. `users.tenant_id` is
`ON DELETE RESTRICT`, so the tenant row can only go once its users are gone.

## Interaction with other plans

- **Storage quotas.** Per-user quotas are unchanged. A per-tenant quota (the sum of its users) is
  a natural addition, and the per-tenant storage root makes it cheap to report. The free-space
  check (`disk_space`) is shared by all tenants on the same disk: one tenant filling the disk
  stops uploads for all of them. Worth a per-tenant quota before hosting strangers.
- **Object storage.** Its plan takes an optional key prefix (`HOMESPACE_STORAGE_URL`
  `s3://bucket/prefix`). Per tenant: tenant 1 uses the configured prefix, tenant *n* uses
  `<prefix>/tenants/<n>/`. A bucket per tenant is possible later through `TenantSecrets`
  (`HOMESPACE_STORAGE_URL_3`), which would also let a tenant keep its data in its own account.
- **Native Tailscale.** The server joins one tailnet as one node (`homespace.<tailnet>.ts.net`).
  With tenants, the tailnet name is just another domain: in `host` mode it has to be a
  `tenant_domains` alias of exactly one tenant, so the tailnet only reaches that tenant. Several
  tenants over Tailscale would need one tailnet node per tenant; out of scope here.

## Testing

- A two-tenant test that a transfer to a user of another tenant is refused (the check is in
  `create_transfer`, `server/crates/db/src/transfers.rs`, but has no test).
- Migration test on a database with users, identities and login attempts: everything is in
  tenant 1, sign-in, refresh and OIDC still work in `single` mode without new variables.
- Tests for the tenant CLI, storage roots and tenant deletion as they land.

## Steps

Phase 1, each a reviewable PR:

1. **CLI and administration.** `homespace-ctl tenant ...`, server-wide facts hidden from
   `/admin/status` for other tenants.
2. **Storage roots** for new tenants, tenant deletion through the user-deletion job.
3. **Docs.** `docs/multi-tenancy.md` for operators: DNS, proxy `Host`, variables per tenant
   (`{NAME}_{ID}`), IdP callback per tenant, restarting after changes.

Phase 2, optional:

4. Row-level security as a second line of defence: `tenant_id` denormalised onto the owned
   tables with composite foreign keys (`users_tenant_id_key` is already there for them),
   `SET LOCAL homespace.tenant_id` per transaction, and policies.
5. A vault implementation of `TenantSecrets` (HashiCorp Vault / OpenBao, Azure Key Vault), and
   reloading tenants without a restart.

## Open questions

1. **`/admin/status` for tenant administrators**: hide server-wide facts (disk, database,
   storage path, configuration) from tenants other than 1, or from every tenant once there are
   two?
2. **Server operator in the web UI**: is the CLI enough to manage tenants, or should tenant 1's
   admins become server admins who can see and manage other tenants?
3. **Per-tenant limits**: should upload size, transfer size, TTLs and a total quota become
   per-tenant settings now, or stay server-wide?
4. **Tenant storage root**: per-tenant directories for new tenants only (recommended, no data
   moves), or also move tenant 1 under `tenants/1/` for a uniform layout?
5. **Reload**: is a restart after `homespace-ctl tenant add` acceptable for now?
6. **Domain aliases**: should an alias redirect browsers to the primary domain (one cookie, one
   origin), or serve them as they are?
