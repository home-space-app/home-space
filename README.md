# home-space

Web site: [https://home-space.app](https://home-space.app)

## Designs

The UI designs for every client live in Penpot, which is the single source of truth: the file
**Home Space Client**, with one page per platform (Desktop, Web, Android, iOS). Colours, radii,
spacing and type sizes are Penpot design tokens (token sets `core`, `mode/*`, `android/*` and
`ios/*`); switch the **Mode** theme between Light and Dark to see every page in the other
appearance. The designs are not kept in this repository.

The product site has its own Penpot file, **Web Site**: [open](https://design.penpot.app/?screen=workspace&team-id=d3aee43a-8d21-8092-8008-e8ca87f0cb91&project-id=124ca123-b2be-80ce-8008-e8cc36166a1c&file-id=d3aee43a-8d21-8092-8008-e94f65479b3a&page-id=d3aee43a-8d21-8092-8008-e94f65479b3b).

Pages:

- [Desktop](https://design.penpot.app/?screen=workspace&team-id=d3aee43a-8d21-8092-8008-e8ca87f0cb91&project-id=124ca123-b2be-80ce-8008-e8cc36166a1c&file-id=124ca123-b2be-80ce-8008-e8e7873acf90&page-id=124ca123-b2be-80ce-8008-e8e7873acf91)
- [Web](https://design.penpot.app/?screen=workspace&team-id=d3aee43a-8d21-8092-8008-e8ca87f0cb91&project-id=124ca123-b2be-80ce-8008-e8cc36166a1c&file-id=124ca123-b2be-80ce-8008-e8e7873acf90&page-id=a1e49826-f19a-8041-8008-e92a55d71661)
- [Android](https://design.penpot.app/?screen=workspace&team-id=d3aee43a-8d21-8092-8008-e8ca87f0cb91&project-id=124ca123-b2be-80ce-8008-e8cc36166a1c&file-id=124ca123-b2be-80ce-8008-e8e7873acf90&page-id=a1e49826-f19a-8041-8008-e92a486bc5c1)
- [iOS](https://design.penpot.app/?screen=workspace&team-id=d3aee43a-8d21-8092-8008-e8ca87f0cb91&project-id=124ca123-b2be-80ce-8008-e8cc36166a1c&file-id=124ca123-b2be-80ce-8008-e8e7873acf90&page-id=a1e49826-f19a-8041-8008-e92a50a1d5a8)

## Server

Rust workspace in `server/`: `db` (sqlx: Postgres or SQLite), `auth` (argon2 + JWT access/refresh tokens, optional OpenID Connect sign-in),
`files` (blobs on disk + ownership-scoped tree), `search` (full-text index), `notifications`
(per-user websocket events), `api` (axum REST + `/ws`), `app` (the `homespace` server binary),
`ctl` (`homespace-ctl`, the administration commands).

```sh
cd server
cp .env.example .env            # set HOMESPACE_JWT_SECRET: openssl rand -base64 48
./scripts/db.sh up              # Postgres in podman (down | destroy | psql | logs),
                                # or DATABASE_URL=sqlite://./homespace.db in .env, no service needed
cargo run -p app                # http://127.0.0.1:8080/api/v1; migrates the database on start
cargo run -p ctl -- --env-file .env user add me --admin # in another terminal; prompts for a password (8-1024 characters); there is no public signup
```

Administrators get the Administration page in the web client (server status, disk and storage
per user, and a Users tab to add, edit, disable and delete accounts), but no access to other
users' files. Grant or revoke the role with `homespace-ctl user admin <username> [--revoke]`; `user list` marks
administrators, disabled users and users marked for deletion.

| Variable | Default | |
|---|---|---|
| `DATABASE_URL` | required | `postgres://user@host:5432/homespace`, or `sqlite:///path/to/homespace.db` for SQLite (the file is created on first start). See [SQLite](#sqlite). |
| `HOMESPACE_BIND` | `127.0.0.1:8080` | Address the server listens on (`0.0.0.0:8080` in the container). |
| `HOMESPACE_TRUST_FORWARDED_FOR` | `false` | Take the client's address from `X-Forwarded-For`. Set it to `true` behind a reverse proxy that sets the header (the [nginx example](docs/nginx/example.domain.com.conf) does): wrong passwords are counted per client address, and without it everyone behind the proxy counts as one client. Leave it off when clients reach the server directly, since they could forge the header. |
| `HOMESPACE_STORAGE` | `local` | Where file content is kept. Only `local` exists today; object storage is planned ([docs/todo/object-storage.md](docs/todo/object-storage.md)). |
| `HOMESPACE_STORAGE_ROOT` | `./data` | Directory for the local backend (`/data` in the container). |
| `HOMESPACE_PORT` | unset | Host port the container is published on. Compose maps it to the container's 8080; the server only shows it on the Administration page. |
| `HOMESPACE_DB_PASSWORD`, `HOMESPACE_DB_PASSWORD_FILE` | unset | Password of the database user, used instead of one in `DATABASE_URL` (so the URL can stay free of secrets and the password needs no URL encoding). The `_FILE` form reads it from a file, such as a Docker/Podman secret. `homespace-ctl` reads them too. |

Every database test runs twice, as `<case>::postgres` and `<case>::sqlite`. The Postgres half
needs the database running and `DATABASE_URL` set (`.env` is picked up); the SQLite half makes its
own file in a temporary directory. `cargo test --workspace` runs both, and
`cargo test --workspace -- sqlite` only the SQLite half, which needs no service.

### SQLite

Postgres is the recommended database. SQLite is for small machines, such as a Raspberry Pi: the
database is one file, with no database server, container or password, and it needs little memory.
Set `DATABASE_URL=sqlite:///path/to/homespace.db`; the server creates the file and migrates it on
start. Everything works the same on both, clients cannot tell them apart, and the Administration
page names the database, its version and its size.

- **Where:** keep the file on the same disk as the files, not on an SD card, which a database
  wears out. `homespace-ctl install` warns when the database would land on one. In the container
  the file goes in `/db` (`sqlite:///db/homespace.db`), a directory or volume of its own.
- **Files:** next to `homespace.db` SQLite keeps `homespace.db-wal` and `homespace.db-shm`. Back
  up the three together while the server is stopped, or use `sqlite3 homespace.db ".backup copy.db"`
  while it runs.
- **Writes:** one at a time, which is plenty for a household. Reads run in parallel.
- **Switching:** there is no conversion between Postgres and SQLite yet; pick one when installing.
  A new secondary on the other database copies everything, though (see below).

### Primary and secondary

A second instance, such as a Raspberry Pi next to the main server, can keep a live copy of
everything: accounts, files, versions, shares, sessions. The **primary** takes all requests; a
**secondary** copies each change within about a second and answers clients with
`503 not-primary`. Either can run Postgres or SQLite. Plan and status:
[docs/todo/replication.md](docs/todo/replication.md).

```sh
# on the primary
homespace-ctl cluster init --name n100 --url http://n100.lan:8080
homespace-ctl cluster add-secondary --name pi        # prints the join command with a token

# on the secondary: a fresh install, same version, same HOMESPACE_SECRETS_KEY, JWT secret,
# single sign-on settings and HOMESPACE_PUBLIC_URL (per tenant)
homespace-ctl cluster join http://n100.lan:8080 --name pi --url http://pi.lan:8080 --token …
homespace-ctl cluster status                          # on either: role, epoch, lag, the others
```

Moving the primary role:

- **Planned:** `homespace-ctl cluster switchover` on the secondary. The primary stops taking writes
  (clients get 503 and retry), the secondary catches up and copies the content, then takes over;
  the old primary follows it by itself. No write is lost.
- **The primary is gone:** `homespace-ctl cluster promote --yes` on the secondary. Writes the old
  primary made after the secondary's last applied change are not on it. Other secondaries move
  to the new primary by themselves.
- **The old primary comes back:** it sees the newer epoch and stops taking writes (fencing). If it
  wrote nothing the new primary lacks, it follows by itself. Otherwise
  `homespace-ctl cluster rejoin --yes` on it sends those files to their owners' Lost & Found on
  the new primary (in "Recovered from n100 <date>"), then copies everything from it again.

Then point the proxy at the new primary. Nothing depends on where the proxy runs: it only needs
to send clients to one instance, and every other instance answers `503 not-primary`. Or list
every instance in nginx and let the 503 move traffic by itself:
[docs/nginx/cluster.conf](docs/nginx/cluster.conf). An instance that stops taking writes closes
its WebSockets, so clients reconnect to the new primary.

- A secondary compares its secrets key, JWT secret, single sign-on settings and public URL with
  the primary's (as SHA-256 fingerprints) each time it signs in, and copies nothing while one
  differs; `cluster status` names the setting. A promoted secondary with other keys would sign
  everyone out or fail to open authenticator apps.
- The admin page (Server status) shows the cluster on the primary: each secondary's address,
  how many changes and files it still has to copy, and when it last asked for changes.

- The instances reach each other's server port directly (`/internal/cluster/*`, signed in with
  their tokens) and ask each other for their epoch every 5 s; put them on a private network or
  Tailscale.
- `homespace-ctl cluster leave --yes` makes an instance standalone again; its data stays.

### Search

Names are indexed in Postgres (`search_entries`: a weighted `tsvector` with a GIN index), or in an
FTS5 table on SQLite (`search_fts`, ranked with `bm25`), when a node is created or renamed; deleting a node removes its entry. Files in the recycle bin are not
indexed (nor is the bin itself) and are indexed again when restored. On startup the server indexes
anything missing, and `cargo run -p ctl -- --env-file .env search reindex [--all]` does the same on demand
(`--all` drops the index first).

File content is indexed through `ContentProvider`s (`server/crates/search/src/provider.rs`). None
are registered yet, so only names are searched. To add one, implement the trait (`id`, `version`,
`accepts`, `extract`) and pass it to `SearchIndex::start` in `server/crates/app/src/main.rs`.
Extraction runs in a background worker after upload or replace, and the startup/`reindex` pass
re-extracts files whose content or provider version changed. Content matches rank below name
matches.

### Names and versions

Names are unique per folder and kind (case-sensitive), so a file and a folder may share a name.
Creating a folder or renaming onto a taken name is a 409. Everything else resolves collisions:

- Uploading (or replacing) a file whose name exists: identical content (size + SHA-256) is ignored
  (200); different content archives the old content as a version and bumps `version`.
- Moving a file onto a same-named file keeps the destination node. Identical content drops the source;
  different content archives the destination's content and the moved content becomes current. The
  source's older versions are appended to the history, and the dates become the earliest
  `created_at` and the latest `updated_at` of both.
- Moving a folder onto a same-named folder merges it recursively into the destination, applying
  the file rule to each conflict; the source folder is removed.

Deleting moves files to the recycle bin instead of removing them. Deleting a file bins it;
deleting a folder bins every file below it (flat, each remembering its `original_path`) and
removes the folders, so folders are never in the bin. Binned files keep their id, content and
versions, and may share names: uniqueness only applies to live nodes, so a deleted file never
blocks its name. They disappear from listings, search and every node endpoint (404) until they
are restored or purged.

Every user has two special folders, created with the user. The recycle bin is a hidden root
folder (`.recycle-bin-<id>`) that no node endpoint lists or accepts (404). `Lost & Found` is a
root folder that restored files land in, directly under their own names. It can be renamed
or moved but not deleted, nor can a folder containing it (409).

Restoring (`POST /trash/restore`) and moving several nodes (`POST /nodes/move`) take an
`on_conflict` mode for files whose name is taken at the destination, or that share a name within
the selection (folders merge and never clash):

- `abort` (default): change nothing and return the `conflicts` (the path relative to what is
  moved, or the original path when restoring; `existing` is null for a clash within the selection).
- `override`: apply the move rule above; of several same-named binned files, the most recently
  deleted ends up current and the older ones become versions.
- `skip`: never modify the destination, and return the clashing files in `skipped`. A restore
  leaves them in the bin (all of them, for same-named files in the selection); a move puts them
  in the bin with their current path, so the source folders they leave behind are removed.

Previous versions live in `file_versions`; their blobs are under `<storage>/versions/`.
Folders have the MIME type `inode/directory`.

Nodes and versions carry `edited_on`, the id of the registered device that wrote the content
(or created the folder), for "Edited on Laptop". A trigger sets it from the transaction's device
when a node is created or its content changes; renames and moves keep it. Clients name the
device through `GET /devices`.

### Uploads

After signing in, clients read `HOMESPACE_UPLOAD_CHUNK_BYTES` from `GET /capabilities` as
`upload_chunk_bytes`. Files up to that size go up in one request; larger ones in chunks of that
size (`/uploads`), so no request exceeds a proxy's body limit, and an interrupted upload continues
from the bytes the server already has. A client that cannot read the capabilities uses 512 KiB,
which stays below nginx's default limit of 1 MiB. Unfinished uploads are kept under `<storage>/uploads/`. See
[`docs/chunked-upload.md`](docs/chunked-upload.md).

| Variable | Default | |
|---|---|---|
| `HOMESPACE_MAX_UPLOAD_BYTES` | 10737418240 (10 GiB) | Largest file accepted, however it is uploaded. |
| `HOMESPACE_UPLOAD_CHUNK_BYTES` | 33554432 (32 MiB) | Largest request of any upload, single or chunked. Keep it below the proxy's limit (Cloudflare: 100 MB). It does not limit the file size. |
| `HOMESPACE_UPLOAD_EXPIRY_HOURS` | 24 | Unfinished uploads idle this long are deleted. |
| `HOMESPACE_USER_DELETION_DELAY_MINUTES` | 10 | How long after an administrator deletes a user their account and files are removed. The user is signed out at once and the deletion can be cancelled until then. |
| `HOMESPACE_TRANSFER_TTL_HOURS` | 24 | Files sent to a device are deleted this long after they were sent, received or not ([`docs/send-to-device.md`](docs/send-to-device.md)). |
| `HOMESPACE_MAX_TRANSFER_BYTES` | unset | The most bytes one transfer to a device may hold. |

A reverse proxy needs a body limit above `HOMESPACE_UPLOAD_CHUNK_BYTES` on `/api/v1/files` (for
single-request uploads and replacements) and on `/api/v1/uploads`. Larger single requests (from a
script, say) are then refused by the proxy and have to go through `/uploads`. With nginx, a regex
location for `/api/v1/files/{id}/content` (such as one that turns off buffering for downloads)
takes over replacements too, so give it the same limit. See [`docs/nginx/example.domain.com.conf`](docs/nginx/example.domain.com.conf).

A user with a quota (`quota_bytes`, set by an administrator) cannot store more than that. Their
files, previous versions and recycle bin all count, and so do the declared sizes of their
unfinished uploads. Uploads, new versions and saving a received transfer that would go past it
are refused with 507 `quota_exceeded`: a chunked upload when it starts (and again when its last
chunk arrives), a single-request upload as soon as it outgrows the space left. Emptying the
recycle bin or deleting versions frees space. Users without a quota are not limited.

Sync clients catch up through a journal of changes (`GET /changes?since=<cursor>`). Every day the
server compacts it to the latest entry of each file and folder, which is all a client reads, so a
client can catch up however long it was away. It does not grow with every edit. Each entry names
the device (`device_id`) that made the latest change, when it came from a client that registered
one.

| Variable | Default | |
|---|---|---|
| `HOMESPACE_CHANGES_RETENTION_DAYS` | unset | Also drop journal entries older than this. A client offline for longer then reads its folders again in full. |

### Disk health

The server watches the SMART health of its host's disks and tells the administrators of the
operator's site before a disk fails. Reading SMART needs root, so a collector runs on the host,
outside the container: `homespace-ctl disks setup` installs `smartmontools`' check as a systemd
timer (`homespace-disks.timer`, every six hours, as root with only the capabilities smartctl
needs) that writes `disks.json` into the installation's `health` directory. The compose file
mounts that directory read-only at `/run/homespace/health`, where the server reads each new report
within a minute. `homespace-ctl disks` prints what the last check found.

The server keeps each disk's history and decides from the counters and how they grow whether a
disk is fine, worth watching, due for replacement or failing (SMART's own verdict, reallocated and
pending sectors, uncorrectable errors, NVMe critical warnings, wear, temperature). Cable and USB
bridge problems (growing CRC errors) are reported apart from the disk's own health. The Server
status page lists the disks and open alerts; administrators see a banner on every page while one
needs action. Alerts at Replace and Failing are repeated weekly and daily until someone
acknowledges them, and one is raised when the collector stops reporting for 13 hours or a disk the
server uses disappears. Disk health is local to each instance of a cluster.

Outside the apps, alerts go to a webhook. ntfy (`HOMESPACE_ALERT_WEBHOOK_FORMAT=ntfy`) pushes them
to a phone; the JSON form (`{title, message, kind, level, reason}`) suits Gotify, Home Assistant
or a script. Watch alerts about a disk the server does not use stay in the apps.

| Variable | Default | |
|---|---|---|
| `HOMESPACE_DISK_HEALTH_DIR` | `/run/homespace/health` | Where the collector's `disks.json` is read. |
| `HOMESPACE_ALERT_WEBHOOK_URL`, `HOMESPACE_ALERT_WEBHOOK_URL_FILE` | unset | Where alerts are posted, such as `https://ntfy.sh/<topic>`. The URL can hold a token, so it can come from a file. |
| `HOMESPACE_ALERT_WEBHOOK_FORMAT` | `json` | `json` or `ntfy`. |

### API (`/api/v1`)

| Method | Path | Purpose |
|---|---|---|
| POST | `/auth/login`, `/auth/refresh`, `/auth/logout` | JWT access + rotating refresh tokens; login (and `/auth/oidc/exchange`) take an optional `device: {id, name, platform}`; after 3 wrong passwords for a username from one client address (an IPv6 /64 counts as one), login answers that address `429 too_many_requests` with `Retry-After` for 30 s, then 1, 2, 4 min and so on (up to a day) until the right password; other addresses are not held up, so guessing cannot lock the owner out, and a device the user has signed in from before has its own count, so it still gets in when its address is blocked; an address is also counted over all usernames and waits after 20 wrong passwords within an hour (30 s doubling up to 15 min), again except for known devices; passwords are checked one per processor at a time, and a sign-in that waits over 5 s for its turn gets `429` too |
| POST | `/auth/device-sessions` | `{label}` (`files` or `share`): the app's own session on a named device starts a second session there for one of its extensions (a File Provider, a share extension), which keeps its own refresh token; returns a `TokenPair` (never a cookie). An app session has one session per label, so a new one ends the earlier one it started; signing the app out, or the device, ends them; 400 for an unknown label, a session without a device, or an extension's own session |
| GET | `/auth/providers` | how users can sign in: `{password, oidc: {name}?}` |
| GET / GET / POST | `/auth/oidc/start`, `/auth/oidc/callback`, `/auth/oidc/exchange` | single sign-on, see [Single sign-on](#single-sign-on) |
| GET | `/me` | current user: `{id, username, lost_and_found_id, is_admin, external}` (`external`: linked to the identity provider, which signs it in and keeps its second factors and passkeys) |
| POST | `/me/password` | `{current_password, new_password}` → 204; ends the user's other sessions, this one stays signed in. A wrong current password is 400 and counts towards the sign-in throttle (429). Not for single sign-on accounts (409 `external-account`) |
| GET | `/storage` | the user's bytes `{usage: {files, versions, trash}, disk: {total, available}?}`; versions count binned files too |
| GET | `/admin/status` | administrators only (403 `forbidden` otherwise): version, start time, the storage root's disk, every user's `usage`, the read-only configuration and the database version |
| GET | `/admin/users` | administrators only: every account with its role, sign-in method, `disabled`, `quota_bytes`, `delete_at`, `usage`, device count and `last_seen_at` |
| POST | `/admin/users` | `{username, password, is_admin?, quota_bytes?}`: creates a password account (201; 409 `conflict` if the name is taken) |
| PATCH | `/admin/users/{id}` | `{is_admin?, disabled?, quota_bytes?}` (`null` removes the quota; see [Uploads](#uploads) for how it is enforced). Disabling signs the user out and refuses sign-in (403 `forbidden`). Administrators cannot demote or disable themselves |
| PUT | `/admin/users/{id}/password` | `{password}`: a new password; signs the user out everywhere. A single sign-on account becomes a local one (see [Single sign-on](#single-sign-on)). Needs the administrator's recent sign-in (403 `reauthentication-required`) |
| GET | `/admin/users/{id}/devices` | the account's devices, most recently seen first |
| DELETE | `/admin/users/{id}` | marks the account for deletion `HOMESPACE_USER_DELETION_DELAY_MINUTES` from now and signs it out; a background job then deletes it with all its files |
| DELETE | `/admin/users/{id}/deletion` | cancels a pending deletion |
| GET | `/admin/groups` | administrators only: every user group with its `members` (`{id, username}`) |
| POST | `/admin/groups` | `{name}`: creates a group (201; 409 `conflict` if the name is taken) |
| DELETE | `/admin/groups/{id}` | unassigns the group's members and deletes it; their accounts stay |
| PUT, DELETE | `/admin/groups/{id}/members/{user_id}` | assigns or unassigns a user; returns the group |
| GET | `/admin/disks` | the operator's administrators only (404 on a hosted site): the collector's state (`not_set_up`, `waiting`, `current`, `stale`), its last report and every disk with its health, findings and roles. See [Disk health](#disk-health) |
| GET, PATCH | `/admin/disks/{id}` | one disk; `{retired: true}` marks a disk that was taken out (its alerts resolve and it leaves the list), `false` takes that back |
| GET | `/admin/disks/{id}/samples?since=` | the disk's counters at each check, oldest first (a year by default) |
| GET | `/admin/disks/{id}/report` | smartctl's JSON of the disk's last check that had data |
| GET | `/admin/alerts` | open server alerts (`disk_health`, `disk_missing`, `health_stale`, `disk_connection`) at `watch`, `replace` or `failing` |
| POST | `/admin/alerts/{id}/acknowledgement` | marks an alert as seen: reminders stop until it gets worse |
| POST | `/admin/alerts/test` | sends a test through every notification channel and says how each went |
| GET | `/capabilities` | what the server supports: `{upload_chunk_bytes, stream_tickets, version, features}`; see [docs/versioning.md](docs/versioning.md) |
| GET | `/nodes?parent_id=` | list folder (root when omitted) |
| GET / PATCH / DELETE | `/nodes/{id}` | metadata / rename or move / delete (to the recycle bin; 409 for Lost & Found) |
| POST | `/nodes/move` | `{ids, parent_id, on_conflict?}` → `{moved, skipped, conflicts, target}`; `on_conflict` is `abort` (default: report clashes, change nothing), `override` (merge) or `skip` (destination untouched, clashing files go to the recycle bin) |
| POST | `/folders` | `{parent_id?, name}` |
| POST | `/files?name=&parent_id=` | raw-body streaming upload (201 new, 200 unchanged or new version) |
| GET / PUT | `/files/{id}/content` | download / replace content |
| POST | `/uploads` | `{name, parent_id?, size, modified_at?, mime?, node_id?, keep_both?, version_of?, auto_upload?, transfer_item_id?}` → 201 `{id, offset, size, chunk_size}`; starts a resumable upload (`node_id` replaces that file's content; `transfer_item_id` uploads a file of a transfer; for the other options see [`docs/chunked-upload.md`](docs/chunked-upload.md)) |
| PATCH | `/uploads/{id}` | raw-body chunk with `Upload-Offset: N` → `{offset, node?}`; 409 with the right offset on a mismatch, `node` once complete |
| GET / HEAD / DELETE | `/uploads/{id}` | current offset (also in `Upload-Offset`) / cancel |
| GET | `/uploads?this_device=` | unfinished uploads `{id, parent_id?, node_id?, name, size, device_id?, transfer_item_id?, updated_at}`, or only the calling device's |
| GET | `/devices` | the user's devices: `{id, name, platform, created_at, last_seen_at, signed_in, current, uploads, visibility, visible_to?, visible_to_groups?, version?, compatibility?}` |
| PATCH / DELETE | `/devices/{id}` | rename `{name}` / remove: sign it out, decline the files waiting for it and take it off the list (it comes back if it signs in again) |
| DELETE | `/devices/{id}/sessions` | sign out: end its sessions and cancel its unfinished uploads (it stays listed) |
| PUT | `/devices/{id}/visibility` | `{visibility, users?, groups?}`: who can send files to the device: `owner` (default), `hidden`, `everyone` or `users` (the owner plus `users` and the members of `groups`; without `groups` the device keeps the groups it has) |
| GET | `/devices/targets` | the devices the caller can send to, grouped by user, own first: `[{user: {id, username}, own, devices: [{id, name, platform, signed_in, online, current}]}]` |
| GET | `/users` | the other users `[{id, username}]`, for choosing who sees a device or a share |
| GET | `/groups` | every user group `[{id, name}]`, for choosing who sees a device or a share |
| POST | `/transfers` | `{recipient_id, recipient_device, items: [{path, kind, size?, node_id?, mime?, modified_at?}], message?}` → 201 `{id, state, items: [{id, path, upload_needed}]}`; send files to a device ([`docs/send-to-device.md`](docs/send-to-device.md)) |
| GET | `/transfers/incoming?this_device=`, `/transfers/outgoing` | transfers waiting for the caller (ready or declined) / transfers the caller sent |
| GET / DELETE | `/transfers/{id}` | summary with items (sender or recipient) / cancel (sender) |
| GET | `/transfers/{id}/items/{item}/content` | download one file of a ready transfer (recipient); supports `Range` |
| GET | `/transfers/{id}/archive` | download a ready transfer as one zip (recipient) |
| POST | `/transfers/{id}/received`, `/transfers/{id}/decline`, `/transfers/{id}/save` | recipient: confirm the download / decline / move into the tree under `{parent_id?}`; each removes the transfer's bytes |
| GET | `/nodes/{id}/properties` | predefined properties of a node: `{source_device?}`, the name of the device that last auto-uploaded the file |
| GET | `/nodes/{id}/versions` | previous versions of a file, newest first |
| DELETE | `/nodes/{id}/versions/{version}` | delete a previous version |
| GET | `/files/{id}/versions/{version}/content` | download a previous version |
| GET | `/nodes/{id}/ancestors` | path from the root down to the node's parent |
| GET | `/trash` | binned files, newest first: `{node, original_path, deleted_at}` |
| POST | `/trash/restore` | `{ids, on_conflict?}` → `{moved, skipped, conflicts, target}`; restores into Lost & Found |
| DELETE | `/trash` | empty the recycle bin (permanent) |
| DELETE | `/trash/{id}` | permanently delete one binned file and its versions (404 unless binned) |
| GET | `/search?q=&limit=` | full-text search; every word matches as a prefix, hits carry their `location` |
| POST | `/tickets` | `{scope: "events"}`, `{scope: "download", node_id}`, `{scope: "download_version", node_id, version}` or `{scope: "transfer_item", transfer_id, item_id}` → ticket valid for 30 s and for one request |
| GET | `/ws` | live `node_created` / `node_updated` / `node_deleted` / `trash_changed` / `devices_changed` / `transfer_received` / `transfer_changed` / `resync` events; a user may have 32 sockets open (`429` beyond that) and a client message over 4 KiB closes the socket |
| GET | `/health` | liveness + DB ping |

All node and trash endpoints return 404 for ids owned by someone else. Authenticate with `Authorization: Bearer <access_token>`.
Browsers cannot send that header on a websocket or a plain download link, so `/ws?ticket=` and
`/files/{id}/content?ticket=` accept a short-lived, single-scope, single-use ticket instead.

The apps send their refresh token in the body of `/auth/refresh` and `/auth/logout` and get the next
one back the same way. A browser sets `cookie: true` when it signs in (`/auth/login`,
`/auth/oidc/exchange`): its refresh token then goes into an `HttpOnly`, `SameSite=Strict` cookie
limited to `/api/v1/auth` and is left out of the response, so no script of the page can read it.
Requests that use the cookie, and the websocket, are refused with 403 unless their `Origin` is the
server itself: the `Host` they were sent to, or `HOMESPACE_PUBLIC_URL`. A reverse proxy must
therefore pass `Host` on unchanged or that variable must be set. All tabs of a browser share the
cookie; when two refresh at the same moment, the second gets an access token for the same session
within 10 s instead of ending it.

Every response carries `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`,
`Referrer-Policy: no-referrer` and a `Content-Security-Policy`: nothing at all for API responses
(which are also `Cache-Control: no-store`), and for the web client only its own files, with the
scripts written into its `index.html` allowed by their hashes.

## Shared protocol

`shared/protocol` holds the wire types (DTOs, events, error codes, route paths) used by the
server and every client. It has no server dependencies and compiles to WebAssembly.

## Clients

Rust workspace in `clients/`: `api-client` (typed HTTP client with serialized token refresh,
shared by every client), `web` (Leptos CSR app), `desktop` (iced) and `mobile-core` (the same
client for the mobile apps). A CLI is planned.

The desktop and mobile apps refuse to sign in to an `http://` server outside the home network,
where the password would cross the internet unencrypted. Plain `http://` stays allowed for this
machine, private and link-local addresses (including the 100.64.0.0/10 range of VPNs such as
Tailscale) and names only a local network resolves (`nas`, `nas.local`, `files.lan`, `*.ts.net`).

The mobile clients live in `clients/mobile`: an Android app (Jetpack Compose) and an iOS app
(SwiftUI), both calling the Rust client through `clients/mobile-core` (UniFFI bindings over
`api-client` and `client-core`). See
[`clients/mobile/README.md`](clients/mobile/README.md).

Needs `rustup target add wasm32-unknown-unknown` and `cargo install trunk --locked`.

```sh
# development: server on :8080, web client with live reload on :8081 (proxies /api)
cd clients/web && trunk serve

# production: one origin serves both
cd clients/web && trunk build --release
cd ../../server && HOMESPACE_WEB_ROOT=../clients/web/dist cargo run -p app
```

The desktop client (`clients/desktop`, iced) runs with `cargo run -p desktop`. It keeps the
session in `~/.local/share/home-space/session.json` (`%LOCALAPPDATA%\HomeSpace` on Windows), so rebuilt dev binaries sign in again without
a keychain prompt; build with `--features keyring` to keep it in the system keyring instead
(macOS Keychain, Secret Service).

On Linux the desktop client keeps running in the system tray once its window is closed, so the
sync goes on in the background. The tray icon (a StatusNotifierItem: KDE, or GNOME with the
AppIndicator extension) opens the window again, tells how the sync is doing, pauses it and quits
the app. While the window is closed, notifications tell about files sent to the computer and sync
problems. Settings → This computer turns the tray and the notifications off and starts the app at
login (`HomeSpace --background`, in the tray), through an XDG autostart entry or, in the Flatpak,
the Background portal. Without a tray, closing the window quits the app, as on Windows.
The icon is the app's coloured one, or a monochrome house like most tray icons, the default on KDE
and GNOME: Settings → This computer switches it. The house is light or dark for the panel: light
on GNOME's top bar, and on KDE as the Plasma style or the colour scheme is.
A second start brings the running app's window back instead of starting another one.

On macOS a monochrome house sits in the menu bar, or the app's coloured icon if Settings → This
computer turns the monochrome icon off. Its menu starts with the sync status, and a
click there opens the window. While the window is closed the app leaves the Dock and the app
switcher, and opening Home Space again (Finder, Spotlight) brings the window back. Starting at login writes a launch agent,
`~/Library/LaunchAgents/io.github.indomitable.home-space.plist`, which System Settings lists under
Login Items. Notifications go through the notification centre, which asks once and only knows the
bundled `Home Space.app`; a `cargo run` build drops them.

Release builds come from `clients/desktop/scripts/build-release.sh <macos|linux|windows>`, which
builds with `--features keyring` for the current CPU and writes to `clients/target/dist/<os>/`:

- `macos`: `Home Space.app` (ad-hoc signed; set `CODESIGN_IDENTITY` to use a real identity) and a
  zip of it. Only an app bundle opens without a Terminal window and shows the Dock icon.
  `--universal` builds for Apple Silicon and Intel together (needs both Rust targets).
- `linux`: a tar.gz with the binary, `home-space.desktop` and the icons.
- `windows` (run from Git Bash): `HomeSpace.exe`, plus a zip when a zip tool is available. Release
  builds have no console window.
The icons in `clients/desktop/packaging` are rendered from `home-space.svg`. The Linux packages
install every size in `packaging/icons/hicolor` (16 to 512 px; KDE shows a generic icon when only
256x256 is there); after changing the SVG, re-render them with
`clients/desktop/scripts/render-icons.sh` (needs `rsvg-convert`).

The Linux client is also packaged as a Flatpak (`app.home_space.HomeSpace`, on the
`org.freedesktop.Platform` runtime). With `flatpak` and `flatpak-builder` installed,
`clients/desktop/scripts/build-flatpak.sh` builds `clients/target/dist/flatpak/HomeSpace-<version>-linux-<arch>.flatpak`
(`--install` also installs it for the current user). The build is offline, so the script first lists
the crates from `Cargo.lock` in `packaging/flatpak/cargo-sources.json` with
`scripts/generate-flatpak-sources.sh` (git and python3). The sandbox can reach the network, the home
folder (sync folders are changed in place) and the Secret Service keyring; sync folders outside home
need an override (`flatpak override --user --filesystem=/mnt/data app.home_space.HomeSpace`).
CI builds the bundle on pull requests that touch the desktop client, and tagged releases attach it.

Tagged releases also attach a Windows zip (`HomeSpace.exe`, unsigned, so SmartScreen warns on the
first launch) and Linux `.deb` and `.rpm` packages (x86_64). The packages install `HomeSpace` to
`/usr/bin` with its desktop entry and icons; their contents are set in `[package.metadata.deb]` and
`[package.metadata.generate-rpm]` of `clients/desktop/Cargo.toml`, and can be built locally with
`cargo deb -p desktop` and `cargo generate-rpm -p desktop` (after a release build) from `clients/`.
The server image on Docker Hub covers `linux/amd64` and `linux/arm64`.

## Single sign-on

Besides passwords, users can sign in through any OpenID Connect provider: Auth0, Keycloak,
Authentik, Zitadel and so on. home-space is a confidential client of the provider (authorization
code flow with PKCE); once the provider has vouched for the user, home-space issues its own
tokens, so the rest of the API works as before. Setting `HOMESPACE_OIDC_ISSUER` turns it on:

| Variable | |
|---|---|
| `HOMESPACE_PUBLIC_URL` | Address users reach the server at, e.g. `https://files.example.com`. Required. (Without single sign-on it is optional, and names the origin the web client is served from when a proxy does not pass `Host` on.) |
| `HOMESPACE_OIDC_ISSUER` | Issuer URL of the provider. Required. |
| `HOMESPACE_OIDC_CLIENT_ID`, `HOMESPACE_OIDC_CLIENT_SECRET` | The client registered at the provider. The secret can also come from a file named by `HOMESPACE_OIDC_CLIENT_SECRET_FILE`. |
| `HOMESPACE_OIDC_NAME` | Label on the sign-in button (default `Single sign-on`). |
| `HOMESPACE_OIDC_REQUIRED_GROUP` | Only members of this group may sign in. Optional. |
| `HOMESPACE_OIDC_GROUPS_CLAIM` | ID token claim listing the groups (default `groups`). |
| `HOMESPACE_OIDC_SCOPES` | Default `openid profile email`. |
| `HOMESPACE_PASSWORD_LOGIN` | `false` turns off passwords: users sign in with the provider, and local accounts with a passkey. Default `true`. |

The issuer and public URL must use https (plain http is accepted for `localhost` only). Register
`<HOMESPACE_PUBLIC_URL>/api/v1/auth/oidc/callback` as the redirect URI at the provider.

- **Keycloak:** create a confidential client in your realm with the standard flow on; the issuer
  is `https://<host>/realms/<realm>`. For groups, add a *Group Membership* mapper (full path off)
  to the client's dedicated scope.
- **Auth0:** create a *Regular Web Application*; the issuer is `https://<tenant>.<region>.auth0.com/`
  (with the trailing slash). Auth0 only puts custom claims in tokens under a namespace, so for
  groups add an Action that sets e.g. `https://files.example.com/groups` on the ID token and
  point `HOMESPACE_OIDC_GROUPS_CLAIM` at it.

A user is created on first sign-in, named after `preferred_username`, then the e-mail's local
part, then the subject (a number is added if the name is taken). Accounts are matched on the
provider's stable subject id, never on e-mail. The provider signs them in and keeps their
two-factor sign-in and passkeys, so they get no password, authenticator app, recovery codes or
passkeys here (409 `external-account`); folder keys for protected folders they do get. To confirm
a sensitive change they sign in at the provider again.

An administrator who sets a password for such a user, in the user's panel or with
`homespace-ctl user passwd`, turns them into a local account: the link to the provider is removed
and they are signed out everywhere. Their next sign-in through the provider then creates a new,
empty user (with a number added to the name), so tell them to sign in with the password instead.

Desktop clients open the system browser and receive the result on a loopback port; the web client
is redirected to `/login/callback`. In both, the server hands back a 60 second, single-use code
that only the client holding the PKCE verifier can exchange for tokens.

To try it locally with Keycloak (user `demo` / password `demo`, in group `family`):

```sh
podman-compose --profile oidc up -d keycloak     # http://127.0.0.1:8180, admin / admin
cd server && HOMESPACE_PUBLIC_URL=http://127.0.0.1:8080 \
  HOMESPACE_OIDC_ISSUER=http://127.0.0.1:8180/realms/homespace \
  HOMESPACE_OIDC_CLIENT_ID=homespace HOMESPACE_OIDC_CLIENT_SECRET=homespace-dev-secret \
  HOMESPACE_OIDC_NAME=Keycloak HOMESPACE_OIDC_REQUIRED_GROUP=family cargo run -p app
```

The realm (`docs/keycloak/homespace-realm.json`) allows the redirect URIs of the server on 8080 and
of `trunk serve` on 8081; set `HOMESPACE_PUBLIC_URL` to the address the browser uses. Keycloak runs
on the host network name `127.0.0.1` here, so run the server on the host rather than in Compose.

## Compose

`compose.yaml` runs Postgres and the app (API plus the web client, built by the `Dockerfile`) and
can run the whole test suite. Works with `podman compose` / `podman-compose`.

```sh
export HOMESPACE_JWT_SECRET=$(head -c 32 /dev/urandom | base64)   # 32+ characters
podman-compose up -d --build                  # http://127.0.0.1:8080
export DATABASE_URL=postgres://homespace:homespace@127.0.0.1:5433/homespace
homespace-ctl user add me                    # prompts for a password
podman-compose --profile test run --rm test   # server + client tests against the compose Postgres
podman-compose down                           # add -v to also delete the database and files
```

Download `homespace-ctl` from the GitHub release (Linux x86_64, Windows x86_64, macOS Apple Silicon)
or run `cargo run -p ctl --` from `server/`. With `DATABASE_URL` set it talks to the database
directly, here through the Postgres port compose publishes on `127.0.0.1`. It reads no `.env` from
the current directory; `--env-file <path>` names one to read. The server image also contains it
(`compose exec app homespace-ctl ...`).

The server does not start with a signing secret that is shorter than 32 characters, still a
placeholder (`change-me...`) or made of only a few different characters.
The signing secret can also come from a file (`HOMESPACE_JWT_SECRET_FILE`, e.g. a Docker/Podman
secret).

Two-factor sign-in with an authenticator app needs `HOMESPACE_SECRETS_KEY` (or `_FILE`): it seals
the apps' secrets in the database, so a backup does not hand them out. Generate it like the
signing secret and keep it apart from it. Without it nobody can add an app, and everything else
works. `homespace-ctl install`
generates one.

**Rotate the secrets only with `homespace-ctl secrets rotate`.** It replaces the signing secret
and the secrets key together (after a breach nobody can tell which one leaked), seals everything
again with the new key in one transaction, and signs every user out on every device. The old
values open nothing afterwards; there is no "previous" secret that keeps working, and the server
refuses to start while `HOMESPACE_JWT_SECRET_PREVIOUS` or `HOMESPACE_SECRETS_KEY_PREVIOUS` of
earlier versions is set. On a server from `homespace-ctl install` it does everything: stops the
app, seals again, writes the new values where the old ones were and starts the app. Anywhere else
(`--database-url` or `--env-file`) it guides you: stop the server, store the new values it shows
wherever the server reads its secrets (a secret manager, say), and start the server when it is
done. A run that was cut short is finished by running it again.

**Changing `HOMESPACE_SECRETS_KEY` by hand loses data**: authenticator apps sealed with the old
key open with no other. The database records which key they are sealed with,
and the server refuses to start with any other key; put the old one back, then rotate. A user who lost their app and recovery codes is reset by an
administrator in the user's panel, or with `homespace-ctl user reset-2fa <username>`.

Passkeys and security keys need no setting, but they need the web client on the server's https
address, or on `localhost` for development: browsers allow them nowhere else, and never on an IP
address. A site with names of its own, the host of `HOMESPACE_PUBLIC_URL` or its domains in host
mode, takes them only on pages of those names, whatever `Host` a proxy passes on (http only for a
`localhost` name); the address a request was sent to counts only on a server with neither, for
development or on a bare LAN. A passkey belongs to the host name it was made on, so one made on
`files.example.com` does not work when the server is reached as `cloud.example.com`, even when
both are names of the site. (One RP id per site, the host of its public URL, with its other names
allowed through WebAuthn related origins, `/.well-known/webauthn`, may come later.)

Access tokens and tickets are signed with the same secret and each names its kind in a `typ`
claim, so neither is accepted in place of the other.

Access tokens are only accepted while the session they were issued for exists in the database. A
session starts after a verified password or provider login and ends on logout, on refresh token
reuse, on a password change or when it expires. An app's extensions on a device get sessions of
their own from the app's (`/auth/device-sessions`), since a refresh token is single use and they
run in other processes; those end with the app's session, and a password change keeps only the
ones started by the session that changed it (the device id is the client's word, so it is never
what ties them together). So the signing secret alone cannot forge access:
a token it signs for a session that does not exist is rejected, and logging out takes effect at
once rather than when the access token expires.

### Installing on a server

On a Linux server with Docker or Podman (with compose), `homespace-ctl install` sets everything up.
It asks a few questions, writes one `compose.yaml` with its `.env`, starts the server and offers to
create the first administrator:

```sh
homespace-ctl install             # add --dry-run to see the files without changing anything
```

It asks for the container engine (when both are installed), the directory for `compose.yaml`
(default `/opt/homespace`), and whether secrets go into `.env` or into secret files under
`secrets/`. Storage can be container volumes, or host directories owned by a dedicated user, by
default a new `homespace` system user. Then come the database, PostgreSQL (recommended) or SQLite
for small machines (no database container), with the database user and password for PostgreSQL,
the JWT secret (generated unless you give your own), whether a reverse proxy sits in front (for nginx it
writes an example site to `nginx/<server name>.conf`, which you then install yourself), the public
URL, and passwords or single sign-on. The installation directory and the data directories must
not exist yet: the installer creates them and never takes over a directory that is there already. The server is published on a free port on `127.0.0.1`, or on
all interfaces when no proxy is used and the public URL is not local. The database is reachable
only inside the compose network. SQLite keeps its file in the database directory (or a `db`
volume), mounted at `/db` in the app container; when that directory, or the engine's volumes, sit
on an SD card the installer warns. The server image is the release of the same version as
`homespace-ctl` (`homespaceapp/home-space:<version>`). With host directories and PostgreSQL, the host's
`/etc/passwd` is mounted read-only into the Postgres container so it accepts the service user's
uid, which lets it see the host's user names. Steps that need root, such as creating the user and
directories, go through `sudo`. With rootless Podman the containers run
as you (`userns_mode: keep-id`); run the installer with `sudo` to use a dedicated user.

Afterwards `homespace-ctl user ...` and `homespace-ctl search ...` without a `DATABASE_URL` run
inside the app container (`<engine> compose exec app homespace-ctl ...`), which has the database
and the files at hand. `~/.config/home-space/installation.toml` of the user who installed it (or
the file `HOMESPACE_CTL_CONFIG` names) records where the installation is, so run them as that
user. The compose project is named `homespace`; `install` refuses when a
project of that name exists already from another directory (set `HOMESPACE_COMPOSE_PROJECT` to
install a second one). Change settings in `.env`, then run `docker compose up -d` (or
`podman compose up -d`) in the installation directory.

### Running on a server by hand

`compose.prod.yaml` keeps the database and the blobs in directories you choose and runs both
containers as one host user, so only that user (and root) can read them:

```sh
sudo useradd --system --no-create-home --shell /usr/sbin/nologin homespace
sudo install -d -o homespace -g homespace -m 700 /srv/homespace/db /srv/homespace/files

cat > .env <<EOF
HOMESPACE_DB_DIR=/srv/homespace/db
HOMESPACE_DATA_DIR=/srv/homespace/files
HOMESPACE_UID=$(id -u homespace)
HOMESPACE_GID=$(id -g homespace)
HOMESPACE_DB_USER=homespace
HOMESPACE_DB_PASSWORD=$(head -c 24 /dev/urandom | base64 | tr -d '/+=')
HOMESPACE_JWT_SECRET=$(head -c 32 /dev/urandom | base64)
EOF
chmod 600 .env

docker compose -f compose.yaml -f compose.prod.yaml up -d --build
DATABASE_URL="postgres://homespace:$(sed -n 's/^HOMESPACE_DB_PASSWORD=//p' .env)@127.0.0.1:5433/homespace" \
  homespace-ctl user add me
```

The directories must exist and be owned by that user before the first start (mode `700` keeps
everyone else out). With rootless Podman the uid is remapped, so own the directories through
`podman unshare chown` instead, or drop the `user:` lines and rely on the rootless user itself.
The database user and password come from `HOMESPACE_DB_USER` and `HOMESPACE_DB_PASSWORD` (both
default to `homespace`); set your own before exposing anything. They go into `DATABASE_URL`, so keep
the password free of URL-special characters (`@ / : ?`). Postgres only applies them when it first
creates the data directory; for an existing database change the role with `ALTER USER` instead.

Postgres is published on `127.0.0.1:5433` (`HOMESPACE_DB_PORT`) and the app on `127.0.0.1:8080`
(`HOMESPACE_PORT`), so it does not clash with the `scripts/db.sh` database on 5432.
