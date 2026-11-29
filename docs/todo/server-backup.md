# Server backup to S3

> **Status (2026-11-29):** plan only. It replaces the earlier client-side "desktop backup" plan.
> The per-folder sync direction (the desktop's answer to mobile auto-upload) that came out of
> the same discussion is in [sync-modes.md](sync-modes.md). The open questions at the end need answers before phase 1.

## Problem

All content sits on one disk under `HOMESPACE_STORAGE_ROOT`, and the database on the same
machine. A failed disk, a broken server or a lost VPS loses everything. Today the operator has to
build their own backup of both (`homespace-ctl` only dumps the database before an upgrade, see
[server-manager.md](server-manager.md)).

The server should back itself up, on a schedule, to an off-site S3 bucket that the operator owns,
and be able to rebuild from that bucket alone after the server is gone.

## What the user asked for

- The operator configures a **schedule** for backing up the server's data to an **S3 bucket**.
  They can also run a backup **right away** (the first, full one especially).
- File content goes to a **cheap, cold tier** such as S3 Glacier.
- One more object, the **file index** (file name, path, object id, hash, backup date), goes to a
  **frequent-access tier**. It is small and read on every run.
- On each scheduled run the server **pulls the index**, compares it with the current files, and
  uploads **only new or changed files** as new objects.
- **Only the current snapshot** is backed up, no file versions.
- Backup state may also live in the database, but the **index in the bucket stays the source of
  truth**, because restore needs it.
- A **backup log** in the database, shown in the web client.
- After a server loss, the operator points a fresh install at the bucket, pulls the index and
  **restores**.

## Summary of the proposal

| Piece | Choice |
|---|---|
| Target | One S3 (or S3-compatible) bucket per server, set by the operator in the configuration, with an optional key prefix. Credentials in env vars like the object storage plan, never in the database |
| Schedule | In the database, edited in the web admin panel: off, daily at a time, or every N hours. "Back up now" button |
| Content objects | Keyed by **content hash**: `data/<sha256>`. A file renamed, moved or copied between users is not uploaded again, and identical files are stored once |
| Content tier | Configurable storage class, default `GLACIER_IR` (see [Glacier classes](#which-cold-tier)) |
| Index | One object per run, `index/<run-id>.jsonl.zst`, plus `index/latest` pointing at it, both in `STANDARD`. Lists every user, folder and file with path, size, sha256, mtime and object key |
| Comparison | Pull `index/latest`, diff with the current `nodes` by path and hash, upload missing hashes only |
| Deleted files | Leave the next index at once. Their objects are kept until no index younger than the **keep period** (default 90 days) still uses them, then deleted |
| Encryption | Content and index are encrypted on the server before upload (age, with a key the operator keeps), so the bucket provider sees neither names nor data |
| Log | `backup_runs` table: start, end, state, counts, bytes, error. Admin page in the web client |
| Restore | `homespace-ctl backup restore` on a fresh install: read the index, request Glacier retrieval if needed, download and verify every file, rebuild users and the tree |
| Code | A new `server/crates/backup` crate built on the `object_store` crate, the same one the object storage plan uses |

## The bucket layout

```
<prefix>/
  index/latest                     # tiny, STANDARD: {"run": "<id>", "key": "index/<id>.jsonl.zst.age"}
  index/<run-id>.jsonl.zst.age     # STANDARD, one per run, kept for the keep period
  data/<sha256>.age                # GLACIER_IR (configurable), one per distinct content
  meta/format                      # {"format": 1, "server": "0.16.0", "recipient": "age1…"}
```

### Why content-addressed keys

The user's idea was "path to object id". Keying objects by the file's SHA-256 (which the server
already stores on every node) keeps that mapping in the index, but:

- a rename or move only changes the index, no upload and no Glacier early-deletion fee;
- the same photo uploaded by two users, or duplicated in one tree, is stored once;
- the uploader can check that an object exists with a `HEAD` instead of remembering ids;
- restore can verify every file against its key.

The only cost is that an object can be shared by several index entries, so deleting it has to
wait until no kept index uses it (see [Deleted files](#deleted-files-and-the-keep-period)).

### The index

One line per entry, zstd-compressed and then encrypted, so even a server with a million files
gives an index of a few tens of MB:

```jsonl
{"t":"run","id":"…","started":"2026-11-29T02:00:00Z","server":"0.16.0","tenant":1}
{"t":"user","id":"…","username":"ana","display_name":"Ana","quota_bytes":null}
{"t":"folder","owner":"…","path":"/Photos/2026"}
{"t":"file","owner":"…","path":"/Photos/2026/IMG_0001.jpg","size":4182231,"sha256":"…","mime":"image/jpeg","modified_at":"…","backed_up_at":"…"}
```

- `path` is the full path in the owner's tree, as the user asked. Node ids are kept out on
  purpose: a restore makes new ones anyway.
- `backed_up_at` is when that content was first uploaded to the bucket (carried over from the
  previous index while the hash stays the same).
- Users are included, so a restore can recreate the owners of the files. Passwords, sessions,
  second factors and passkeys are not (see open question 3).
- The recycle bin, Lost & Found and the hidden system folders: Lost & Found yes, the bin no
  (open question 4). Versions no, as asked.
- A new index per run, rather than rewriting one object, means a run that dies halfway never
  damages the last good index: `index/latest` moves only after the new index is complete.

## A backup run

1. Take the run lock (`pg_try_advisory_lock`), so two runs (a schedule and "Back up now", or two
   server replicas) never overlap. Insert a `backup_runs` row, `state = 'running'`.
2. Read `index/latest` and the index it names. On the first run there is none: everything is new.
   If the bucket's `meta/format` names another encryption recipient, stop with an error rather
   than mix keys.
3. Stream the current files from the database, ordered by owner and path, and build the new
   index entries.
4. For each file whose hash is not in the previous index, check `HEAD data/<sha256>.age` (it may
   be there from another path or a run that died) and upload it if missing: read the blob,
   encrypt, multipart upload with the configured storage class. Several uploads in parallel
   (default 4), throttled by an optional bandwidth limit.
5. Upload the new index, then overwrite `index/latest`.
6. Delete objects whose keep period has passed (next section).
7. Finish the `backup_runs` row with counts (new, changed, unchanged, removed files; bytes
   uploaded; objects deleted) and `state = 'succeeded'`, or `'failed'` with the error.

Files change while a run reads them. Each blob is read once; if a user replaces the file
meanwhile, the run still has the old content open and backs that up, which is a consistent
version of that file. The next run picks up the new one. A file that cannot be read is logged and
left out of the index for this run (the previous entry is carried over, so it is not counted as
deleted), and the run ends as `'partial'`.

A failed upload is retried a few times with backoff. A run that fails leaves `index/latest` on the
last good run, so nothing already backed up is lost; the next run continues, and the `HEAD` check
skips what got uploaded.

### Comparing with the index, not only the database

The user asked for the index to be the source of truth. Pulling it each run costs one `GET` from
the frequent tier and catches a bucket that was changed or rolled back behind the server's back.
The database also keeps `backup_runs.index_key` and `index_etag`: when the pulled `index/latest`
does not match the last run the server wrote, the run logs a warning ("the bucket changed since
the last backup") and goes on from what the bucket says.

### Deleted files and the keep period

"Only the current snapshot" means a deleted file leaves the next index. Deleting its object at
once has two problems: Glacier classes charge for a minimum storage time (90 days for
`GLACIER_IR` and `GLACIER`, 180 for `DEEP_ARCHIVE`), so an early delete costs the same as keeping
it; and a mistake (a user empties a folder, the next run backs up the empty folder) would then be
unrecoverable from the bucket.

So the server keeps the index of every run younger than the **keep period** (default 90 days,
the Glacier minimum) and deletes an object only when no kept index uses its hash. That gives
"restore the server as it was at run X" for free for any run in the keep period, without backing
up versions. Restore always offers the latest run first.

The database keeps a `backup_objects` table (`sha256`, `size`, `first_run`, `last_run`) so that
step 6 needs no bucket listing. A weekly run (or `homespace-ctl backup verify`) lists the bucket
and fixes the table when the two disagree.

### Which cold tier

| Class | Retrieval | Minimum days | Fit |
|---|---|---|---|
| `STANDARD_IA` | Instant | 30 | Small installs that may restore often |
| `GLACIER_IR` (Instant Retrieval) | Instant (milliseconds) | 90 | **Default**: cheap, and a restore needs no thaw step |
| `GLACIER` (Flexible Retrieval) | Minutes to 12 hours, needs a restore request | 90 | Cheaper, slower restore |
| `DEEP_ARCHIVE` | 12 to 48 hours, needs a restore request | 180 | Cheapest, for "disaster only" |

Glacier classes also add per-object overhead (about 40 KB billed per object), so very small files
cost more than their size. The plan does not pack small files into bundles in phase 1 (open
question 6). S3-compatible providers (Backblaze B2, Hetzner, Wasabi, MinIO) mostly have one
class; the setting is then ignored with a warning in the log.

## Configuration

Like the object storage plan, the target and its credentials are the operator's, set in the
environment, because the server must reach them even when the database is the thing being
restored:

```
HOMESPACE_BACKUP_URL=s3://my-bucket/home-space      # bucket and optional prefix
HOMESPACE_BACKUP_REGION=eu-central-1
HOMESPACE_BACKUP_ENDPOINT=                           # for S3-compatible providers
HOMESPACE_BACKUP_ACCESS_KEY_ID=…
HOMESPACE_BACKUP_SECRET_ACCESS_KEY=…                 # or the usual AWS_* chain / instance role
HOMESPACE_BACKUP_STORAGE_CLASS=GLACIER_IR
HOMESPACE_BACKUP_RECIPIENT=age1…                     # public key; the private key stays off the server
```

Only the public age key is on the server, so a stolen server cannot read old backups; the private
key is needed only for restore and is printed once by `homespace-ctl backup init`, which also
creates `meta/format`. The operator must store it somewhere else; the admin page says so in red
until they tick "I have saved the restore key".

The schedule, keep period, parallelism and bandwidth limit live in the database
(`backup_settings`, one row per tenant), so the admin panel can change them without a restart.
Without `HOMESPACE_BACKUP_URL` the feature is off and the admin page explains how to set it up.

## Schema

```sql
CREATE TABLE backup_settings (
    tenant_id      BIGINT PRIMARY KEY REFERENCES tenants (id),
    schedule       TEXT NOT NULL DEFAULT 'off'
                   CHECK (schedule IN ('off', 'daily', 'hourly')),
    daily_at       TIME,            -- server local time, for 'daily'
    every_hours    INTEGER CHECK (every_hours BETWEEN 1 AND 168),
    keep_days      INTEGER NOT NULL DEFAULT 90 CHECK (keep_days >= 1),
    parallel       INTEGER NOT NULL DEFAULT 4 CHECK (parallel BETWEEN 1 AND 32),
    max_kbps       INTEGER,         -- NULL: unlimited
    key_saved_at   TIMESTAMPTZ      -- the operator confirmed the restore key is stored
);

CREATE TABLE backup_runs (
    id             UUID PRIMARY KEY,
    tenant_id      BIGINT NOT NULL REFERENCES tenants (id),
    trigger        TEXT NOT NULL CHECK (trigger IN ('schedule', 'manual')),
    requested_by   UUID REFERENCES users (id) ON DELETE SET NULL,
    state          TEXT NOT NULL CHECK (state IN ('running', 'succeeded', 'partial', 'failed')),
    started_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at    TIMESTAMPTZ,
    files_total    BIGINT NOT NULL DEFAULT 0,
    files_new      BIGINT NOT NULL DEFAULT 0,
    files_changed  BIGINT NOT NULL DEFAULT 0,
    files_removed  BIGINT NOT NULL DEFAULT 0,
    bytes_uploaded BIGINT NOT NULL DEFAULT 0,
    objects_deleted BIGINT NOT NULL DEFAULT 0,
    index_key      TEXT,            -- the index this run wrote
    index_etag     TEXT,
    error          TEXT
);
CREATE INDEX backup_runs_started ON backup_runs (tenant_id, started_at DESC);

-- Per-file problems of a run (unreadable blob, upload failed after retries), for the log.
CREATE TABLE backup_run_issues (
    run_id   UUID NOT NULL REFERENCES backup_runs (id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    owner_id UUID,
    message  TEXT NOT NULL
);

CREATE TABLE backup_objects (
    tenant_id BIGINT NOT NULL,
    sha256    BYTEA NOT NULL,
    size      BIGINT NOT NULL,
    first_run UUID NOT NULL,
    last_run  UUID NOT NULL,        -- the latest run whose index uses it
    PRIMARY KEY (tenant_id, sha256)
);
```

Multi-tenancy: each tenant gets its own prefix (`<prefix>/tenants/<id>/`) and its own runs, so a
tenant can be restored on its own. Single mode uses the prefix as it is.

## API and web client

Admin only (the admin panel's guard), and every change asks to re-authenticate:

| Method and path | Purpose |
|---|---|
| `GET /admin/backup` | Configured or not, target (bucket and prefix, no secrets), storage class, settings, last run, next scheduled run, bucket usage from `backup_objects` |
| `PUT /admin/backup/settings` | Schedule, keep period, parallelism, bandwidth; confirm the restore key is saved |
| `POST /admin/backup/runs` | Back up now; 409 while a run is going |
| `GET /admin/backup/runs?cursor=` | The log, newest first |
| `GET /admin/backup/runs/{id}` | One run with its issues |
| `DELETE /admin/backup/runs/current` | Cancel the running backup (it stops after the current uploads; `index/latest` stays on the last good run) |

A `BackupRunChanged` admin event refreshes the page while a run is going. Per
`docs/versioning.md`, `features.rs` gains `SERVER_BACKUP` ("Server backup") in `ALL`; no client
requires it (the web client is built into the server, and the admin page simply shows when the
feature is there).

Web admin panel, new **Backup** tab:

- **Status card**: "Last backup 02:00, succeeded, 1,204 new files, 3.2 GB uploaded", next run,
  bucket and storage class, total size in the bucket, a warning while the restore key is not
  confirmed. **Back up now** (the first time: "Run the first full backup").
- **Schedule**: Off / Daily at [time] / Every [N] hours; keep period; advanced: parallel uploads,
  bandwidth limit.
- **Log**: a table of runs (start, duration, trigger, state, files, bytes); a run expands to its
  counts and issues.

The desktop and mobile apps show nothing.

## Restore

After a server loss there is no web client, so restore is a command of `homespace-ctl`, run on a
fresh install with an empty database and storage root:

```
homespace-ctl backup list                       # runs in the bucket: date, files, size
homespace-ctl backup restore [--run <id>] [--tenant <id>] --key <age identity file>
homespace-ctl backup verify                     # every index entry has its object, sizes match
```

`restore`:

1. Refuses unless the database has no users and the storage root no blobs (the same "only into
   an empty location" rule the user wanted for the desktop restore).
2. Reads the chosen index (default `index/latest`) and prints what it will do: users, files,
   bytes, the storage class and, for `GLACIER` and `DEEP_ARCHIVE`, the retrieval time and an
   estimated cost.
3. For Flexible Retrieval and Deep Archive, sends a `RestoreObject` for every needed object
   (tier `Standard` by default, `--bulk` for the cheapest), saves the progress in a local file and
   exits. Running `restore` again checks which objects are ready and downloads those; it can be
   left in a cron or run by hand until done.
4. Creates the users (with no password: each gets a reset link, or signs in through the
   identity provider), their root folders, Lost & Found and recycle bin, then every folder.
5. Downloads each file, decrypts, checks the SHA-256 against the key, writes it into the storage
   root and inserts the node, keeping `modified_at`. Several in parallel; a file that fails is
   retried and finally reported, and the rest continue.
6. Prints a summary and writes it to the log of the new server as a run with
   `trigger = 'restore'`.

A restore of a single user or folder into a running server (someone deleted a folder 40 days ago)
is a later phase: `restore --user ana --path /Photos/2025 --into "/Lost & Found/Restored"`, and the
admin panel could offer it, since the index gives everything needed.

## Testing

- `backup` crate against `object_store::memory::InMemory` and MinIO in CI: first full run,
  incremental run (new, changed, renamed, deleted, duplicate content), a run that fails halfway
  leaves `index/latest` alone, keep-period deletes, a changed bucket is detected, two runs never
  overlap.
- Restore round trip: back up a seeded server, restore into an empty one, compare every user,
  path and hash. Refusal on a non-empty server.
- Encryption: an index or object from another recipient is refused with a clear error.
- Web: the admin Backup tab with a fake API (Playwright, like the other admin pages).

## Phases

1. `backup` crate: bucket layout, encryption, index format, the run with `backup_runs`, CLI
   `backup init`, `backup now`, `backup list`, `backup verify`.
2. Schedule and keep period in the server's jobs, admin API, web admin Backup tab and log.
3. `homespace-ctl backup restore` for a whole server, including Glacier retrieval.
4. Later: single user or folder restore into a running server, packing small files, a database
   dump next to the index (open question 3), backing up to Azure Blob or a second bucket.

## Open questions

1. **Who sets it up.** The plan makes it an operator/admin feature for the whole server (one
   bucket, credentials in env vars). Did you mean that, or should each user be able to back up
   their own files to their own bucket?
2. **Content-addressed objects.** Is keying objects by SHA-256 (no re-upload on rename, one copy
   of duplicates) fine instead of one object per path?
3. **Database.** The index restores users, folders and files, but not passwords, second factors,
   passkeys, shares, devices or settings. Should each run also upload an encrypted `pg_dump`
   (small, in the frequent tier), so a restore can bring the whole server back?
4. **What is in the snapshot.** Lost & Found yes; the recycle bin, pending transfers and versions
   no. Agreed?
5. **Keep period.** Default 90 days (the Glacier minimum), so a deleted file can still be restored
   from an older run for 90 days. Shorter, longer, or delete at once?
6. **Small files.** Glacier bills about 40 KB per object. Pack files under, say, 128 KB into
   bundles from the start, or leave that for later (the plan)?
7. **Default storage class.** `GLACIER_IR` (instant restore) or `DEEP_ARCHIVE` (cheapest, 12 to
   48 hours to restore)?
8. **Encryption.** Encrypt on the server with an age key whose private half stays off the server
   (the plan), rely on the bucket's own encryption, or make it optional?
9. **Object storage backend.** When the server itself already stores content in S3 (object storage
   plan), should the backup copy server-side between buckets when they are at the same provider?
