# Server backup to S3

> **Status (2026-11-29):** plan only. It replaces the earlier client-side "desktop backup" plan.
> The per-folder sync direction (the desktop's answer to mobile auto-upload) that came out of
> the same discussion is in [sync-modes.md](sync-modes.md). The open questions at the end need
> answers before phase 1.
>
> **Decided (2026-11-29):** the bucket is **append-only**: a run only adds new or changed content
> and never deletes anything. Small files are **packed** into large objects; big files get their
> own object. Encryption is **optional**, with a secret key the operator sets; without it files go
> up in plain.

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
- **Append only**: a backup never deletes from the bucket. It only adds what is new or updated.
- Backup state may also live in the database, but the **index in the bucket stays the source of
  truth**, because restore needs it.
- A **backup log** in the database, shown in the web client.
- Optional **encryption** before upload with a secret key the operator sets (AES suggested, or a
  better algorithm). No secret means plain files. Protected folders need no special case: the
  server encrypts their (already encrypted) content again when a secret is set.
- After a server loss, the operator points a fresh install at the bucket, pulls the index and
  **restores**.

## Summary of the proposal

| Piece | Choice |
|---|---|
| Target | One S3 (or S3-compatible) bucket per server, set by the operator in the configuration, with an optional key prefix. Credentials in env vars like the object storage plan, never in the database |
| Schedule | In the database, edited in the web admin panel: off, daily at a time, or every N hours. "Back up now" button |
| Content objects | Files of 16 MiB or more get their own object, `data/<sha256>`. Smaller files are **packed** into objects of about 64 MiB, `packs/<pack-id>`; the index says which pack, offset and length hold each file (see [Packing](#packing-small-files)) |
| Deduplication | By content hash. A file renamed, moved or copied between users is not uploaded again, and identical files are stored once |
| Content tier | Configurable storage class, default `GLACIER_IR` (see [Glacier classes](#which-cold-tier)) |
| Index | In `STANDARD`. Each run adds a small **delta** (what changed), and every 30th run a **full** index. `index/latest` names the newest full index and the deltas after it. Lists every user, folder and file with path, size, sha256, mtime and where its content is |
| Comparison | Pull `index/latest` and its index files, diff with the current `nodes` by path and hash, upload content whose hash the bucket does not have yet. No `LIST` or `HEAD` calls |
| Append only | Nothing is ever deleted from the bucket. A deleted file only leaves the snapshot; its content stays, so any earlier run can still be restored. The backup credentials need no delete permission |
| Encryption | Optional. When the operator sets a secret key, every file and every index file is encrypted on the server before upload (XChaCha20-Poly1305, a key per file derived from the secret, see [Encryption](#encryption)). Without a secret, everything goes up in plain. Protected folders are not special: their ciphertext is encrypted again when a secret is set |
| Log | `backup_runs` table: start, end, state, counts, bytes, error. Admin page in the web client |
| Restore | `homespace-ctl backup restore` on a fresh install: read the index, request Glacier retrieval if needed, download and verify every file, rebuild users and the tree |
| Code | A new `server/crates/backup` crate built on the `object_store` crate, the same one the object storage plan uses |

## The bucket layout

```
<prefix>/
  meta/format                         # {"format": 1, "server": "0.16.0", "encryption": "xchacha20poly1305" | "none", "key_check": "…"}
  index/latest                        # tiny: {"full": "<run>", "deltas": ["<run>", …]}
  index/<run-id>.full.jsonl.zst   # STANDARD, every 30th run (and the first)
  index/<run-id>.delta.jsonl.zst  # STANDARD, every other run
  data/<sha256>                   # GLACIER_IR (configurable), one file of 16 MiB or more
  packs/<pack-id>                 # GLACIER_IR (configurable), many small files, about 64 MiB
```

Every object is written once and never changed or deleted, except `index/latest`, a pointer of a
few hundred bytes in `STANDARD` that each run overwrites (`STANDARD` has no minimum storage time).
With bucket versioning on, even its old values stay. Because nothing is deleted, the operator can
give the backup key `s3:PutObject` and `s3:GetObject` only, or turn on S3 Object Lock: a stolen
server, or ransomware on it, can add to the backup but not destroy it.

### Content-addressed

The user's idea was "path to object id". The index keeps that mapping, but content is found by its
SHA-256 (which the server already stores on every node):

- a rename or move only changes the index, nothing is uploaded;
- the same photo uploaded by two users, or duplicated in one tree, is stored once;
- restore verifies every file against its hash.

### Packing small files

Cold classes are priced for few large objects:

- a `PUT` to a Glacier class costs several times a `PUT` to `STANDARD` (roughly 6 to 10 times);
- Glacier classes bill about 40 KB of metadata per object, and Instant Retrieval bills every
  object as at least 128 KB;
- Flexible Retrieval and Deep Archive need one restore request per object.

A home server is mostly small files (documents, photos, thumbnails of notes), so one object per
file would make requests and per-object minimums the main cost. So:

- **Files of 16 MiB or more** (configurable) get their own object, `data/<sha256>`, uploaded
  as a multipart upload.
- **Smaller files** are written one after another into a pack, `packs/<pack-id>`, until it
  reaches about 64 MiB (configurable, 32 to 256), then the pack is closed and a new one begins. A
  pack is streamed as a multipart upload, so it needs no local temporary file.
- Each file inside a pack is stored (and, with a secret, **encrypted**) on its own, and the index
  records `pack`, `offset` and `length` for it. Restoring one file from an Instant Retrieval pack
  is a single ranged `GET`; nothing has to be unpacked.
- A file is packed once. A later run that finds the same hash points at the same pack entry.

### The index

One line per entry, zstd-compressed (and encrypted when a secret is set). A full index of a server
with a million files is a few tens of MB; a delta is usually a few KB.

```jsonl
{"t":"run","id":"…","kind":"full","started":"2026-11-29T02:00:00Z","server":"0.16.0","tenant":1}
{"t":"user","id":"…","username":"ana","display_name":"Ana","quota_bytes":null}
{"t":"folder","owner":"…","path":"/Photos/2026"}
{"t":"file","owner":"…","path":"/Photos/2026/IMG_0001.jpg","size":4182231,"sha256":"…","mime":"image/jpeg","modified_at":"…","backed_up_at":"…","pack":"…","offset":1048576,"length":4182455}
{"t":"file","owner":"…","path":"/Videos/trip.mp4","size":912337122,"sha256":"…","mime":"video/mp4","modified_at":"…","backed_up_at":"…","object":"data/<sha256>"}
```

A delta has the same lines plus `{"t":"removed","owner":"…","path":"…"}` (and the same for users
and folders). The snapshot of a run is its full index with every delta up to that run applied in
order.

- `path` is the full path in the owner's tree, as the user asked. Node ids are kept out on
  purpose: a restore makes new ones anyway.
- `backed_up_at` is when that content was first uploaded to the bucket (carried over from the
  previous index while the hash stays the same).
- Users are included, so a restore can recreate the owners of the files. Passwords, sessions,
  second factors and passkeys are not (see open question 3).
- The recycle bin, Lost & Found and the hidden system folders: Lost & Found yes, the bin no
  (open question 4). Versions no, as asked.
- A new index file per run, rather than rewriting one object, means a run that dies halfway never
  damages the last good index: `index/latest` moves only after the new index file is complete.
- Why deltas: with a full index every run and nothing ever deleted, a daily backup of a 30 MB
  index would add 11 GB a year of `STANDARD` storage. Deltas keep that small, and a full index
  every 30 runs (or once the deltas add up to a quarter of the full one) keeps a run's pull and a
  restore to one full file and at most 29 small ones.
- Every run stays restorable forever, as the user's "always appending" implies.

## A backup run

1. Take the run lock (`pg_try_advisory_lock`), so two runs (a schedule and "Back up now", or two
   server replicas) never overlap. Insert a `backup_runs` row, `state = 'running'`.
2. Read `index/latest`, its full index and deltas, and build the last snapshot plus the set of
   hashes the bucket already holds (with where). Add the packs and objects that earlier failed
   runs finished but never got into an index (`backup_content` in the database, see below). On the
   first run there is nothing: everything is new. If `meta/format` says another encryption
   setting, or its `key_check` does not match the configured secret, stop with an error rather
   than mix keys or plain and encrypted content.
3. Stream the current files from the database, ordered by owner and path, and compare them with
   the snapshot by path and hash: new, changed, unchanged, removed.
4. For each new or changed file whose hash the bucket does not have: read the blob, encrypt it
   when a secret is set, and either upload it as its own object (16 MiB or more) or append it to the open pack. Several
   uploads in parallel (default 4, one open pack per worker), throttled by an optional bandwidth
   limit. When a pack or object completes, its entries go into `backup_content`, so a run that
   dies later does not upload them again.
5. Close the open packs, upload the delta (or a full index every 30th run), then overwrite
   `index/latest`.
6. Finish the `backup_runs` row with counts (new, changed, unchanged, removed files; bytes
   uploaded; packs and objects written) and `state = 'succeeded'`, or `'failed'` with the error.

Nothing is ever deleted, so there is no clean-up step.

Files change while a run reads them. Each blob is read once; if a user replaces the file
meanwhile, the run still has the old content open and backs that up, which is a consistent
version of that file. The next run picks up the new one. A file that cannot be read is logged and
left out of the index for this run (the previous entry is carried over, so it is not counted as
deleted), and the run ends as `'partial'`.

A failed upload is retried a few times with backoff. A run that fails leaves `index/latest` on the
last good run, so nothing already backed up is lost. The next run continues, and
`backup_content` tells it which content is already in the bucket. A multipart upload that a crash
left unfinished holds no finished object; the operator should add the S3 lifecycle rule "abort
incomplete multipart uploads after 7 days" (`backup init` prints it), which removes only those
unfinished parts.

### Comparing with the index, not only the database

The user asked for the index to be the source of truth. Pulling it each run costs one `GET` from
the frequent tier and catches a bucket that was changed or rolled back behind the server's back.
The database also keeps `backup_runs.index_key` and `index_etag`: when the pulled `index/latest`
does not match the last run the server wrote, the run logs a warning ("the bucket changed since
the last backup") and goes on from what the bucket says.

### Deleted files

A file deleted on the server leaves the snapshot in the next run's delta (`removed`), and that is
all: its content stays in the bucket, and a restore of an earlier run brings it back. The bucket
only grows. The admin page shows its total size, and how much of it is content no longer in the
latest snapshot, so the operator can see what keeping everything costs.

### Which cold tier

| Class | Retrieval | Minimum days | Fit |
|---|---|---|---|
| `STANDARD_IA` | Instant | 30 | Small installs that may restore often |
| `GLACIER_IR` (Instant Retrieval) | Instant (milliseconds) | 90 | **Default**: cheap, and a restore needs no thaw step |
| `GLACIER` (Flexible Retrieval) | Minutes to 12 hours, needs a restore request | 90 | Cheaper, slower restore |
| `DEEP_ARCHIVE` | 12 to 48 hours, needs a restore request | 180 | Cheapest, for "disaster only" |

As nothing is deleted, the minimum storage times never cost extra. Packing keeps the per-object
overhead and request costs low in every class. S3-compatible providers (Backblaze B2, Hetzner,
Wasabi, MinIO) mostly have one class; the setting is then ignored with a warning in the log.

## Encryption

The bucket is outside the operator's hands, so the operator can set a **secret key** and the
server encrypts everything before it leaves. Without a secret, files and index go up in plain
(zstd only), and the admin page shows "Backups are not encrypted".

**Algorithm: XChaCha20-Poly1305** (authenticated encryption), in the STREAM construction with
64 KiB segments, as `age` and libsodium's secretstream do. The user suggested AES; it would work
(AES-256-GCM in the same construction), but XChaCha20-Poly1305 is the better default here:

- it is fast and constant-time in software, while AES needs CPU instructions that many home
  servers lack (a Raspberry Pi 4, older NAS boxes) and is slow or leaks timing without them;
- its 192-bit nonce can be random with no limit on how many files one key encrypts, where GCM's
  96-bit nonce needs care past a few billion messages;
- it is authenticated: a changed or truncated object fails to decrypt instead of restoring wrong
  data. Segments make it streamable, so a 4 GB video never has to fit in memory, and a broken
  segment is found where it is.

The format records the algorithm, so AES-256-GCM can be added as a second choice if wanted (open
question 8). Crates: RustCrypto `chacha20poly1305` with its `stream` feature, `hkdf`, `sha2`.

**Keys.**

- The secret is 32 random bytes, given as `HOMESPACE_BACKUP_SECRET` (base64) or
  `HOMESPACE_BACKUP_SECRET_FILE` (for Docker secrets). `homespace-ctl backup init --encrypt`
  generates one and prints it once. A passphrase is also accepted and stretched with Argon2id
  (salt in `meta/format`), but a generated key is recommended.
- Each file (each own object, each entry in a pack, each index file) gets its own key:
  `HKDF-SHA256(secret, salt = 32 random bytes stored in front of it, info = "home-space backup v1")`.
  A leaked file key exposes one file, and nonces never repeat across files.
- Object names would leak the plaintext hash (anyone could check whether a known file is in the
  backup), so with a secret `data/<name>` uses `HMAC-SHA256(secret, sha256)` instead of the hash.
  Deduplication still works, as the same content gives the same name.
- `meta/format` keeps a `key_check` (an HMAC of a fixed string), so a wrong secret is caught
  before a run or restore starts, not after hours of failed decrypts.

**What is encrypted.** With a secret, the content of every file and every index file (names,
paths, users, hashes, sizes). Not encrypted: `meta/format`, `index/latest` (only run ids), object
sizes and upload times, which the provider sees anyway.

**Protected folders.** The server holds only their ciphertext and sealed names
([protected-folders.md](protected-folders.md)), and the backup treats them like any other file:
the bytes and `sealed_name` are backed up as they are, and encrypted again when a secret is set.
A restore brings back the same ciphertext, which the user still opens with their security key.

**Changing the setting.** The bucket is append-only, so content is never re-encrypted in place.
Turning encryption on or off, or changing the secret, needs a new prefix
(`HOMESPACE_BACKUP_URL=s3://bucket/home-space-2`): the next run there is a full backup with the new
setting. The old prefix stays readable with the old secret. The server refuses to write to a
prefix whose `meta/format` disagrees with the configuration.

**Losing the secret loses the backup.** The secret sits on the server (it must, to encrypt), so
after a server loss it has to come from somewhere else. The admin page shows a red reminder until
the operator ticks "I have stored the backup secret somewhere other than this server".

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
HOMESPACE_BACKUP_SECRET=…                            # optional; or HOMESPACE_BACKUP_SECRET_FILE
```

`homespace-ctl backup init [--encrypt]` checks the credentials, writes `meta/format` and, with
`--encrypt`, generates and prints the secret.

The schedule, parallelism, pack size and bandwidth limit live in the database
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
    pack_mib       INTEGER NOT NULL DEFAULT 64 CHECK (pack_mib BETWEEN 32 AND 256),
    own_object_mib INTEGER NOT NULL DEFAULT 16 CHECK (own_object_mib BETWEEN 1 AND 1024),
    full_every     INTEGER NOT NULL DEFAULT 30 CHECK (full_every BETWEEN 1 AND 365),
    parallel       INTEGER NOT NULL DEFAULT 4 CHECK (parallel BETWEEN 1 AND 32),
    max_kbps       INTEGER,         -- NULL: unlimited
    secret_saved_at TIMESTAMPTZ     -- the operator confirmed the secret is stored elsewhere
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
    packs_written  INTEGER NOT NULL DEFAULT 0,
    objects_written INTEGER NOT NULL DEFAULT 0,
    index_kind     TEXT CHECK (index_kind IN ('full', 'delta')),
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

-- Where each content hash is in the bucket. A cache of what the index files say, plus content
-- finished by a run that failed before writing its index. Rebuilt from the bucket by
-- `homespace-ctl backup verify --rebuild` (which reads the index files, no LIST).
CREATE TABLE backup_content (
    tenant_id BIGINT NOT NULL,
    sha256    BYTEA NOT NULL,
    size      BIGINT NOT NULL,
    object    TEXT NOT NULL,        -- data/<sha256> or packs/<pack-id>
    "offset"  BIGINT,               -- in a pack; NULL for an own object
    length    BIGINT,
    run_id    UUID NOT NULL,        -- the run that uploaded it
    PRIMARY KEY (tenant_id, sha256)
);
```

Multi-tenancy: each tenant gets its own prefix (`<prefix>/tenants/<id>/`) and its own runs, so a
tenant can be restored on its own. Single mode uses the prefix as it is.

## API and web client

Admin only (the admin panel's guard), and every change asks to re-authenticate:

| Method and path | Purpose |
|---|---|
| `GET /admin/backup` | Configured or not, target (bucket and prefix, no secrets), storage class, settings, last run, next scheduled run, bucket size (all content, and content no longer in the latest snapshot) from `backup_content` |
| `PUT /admin/backup/settings` | Schedule, parallelism, pack size, bandwidth; confirm the secret is stored elsewhere |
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
  bucket and storage class, total size in the bucket, "Encrypted" or "Not encrypted", and a
  warning while the secret is not confirmed as stored elsewhere. **Back up now** (the first time: "Run the first full backup").
- **Schedule**: Off / Daily at [time] / Every [N] hours; advanced: parallel uploads, pack size,
  bandwidth limit.
- **Log**: a table of runs (start, duration, trigger, state, files, bytes); a run expands to its
  counts and issues.

The desktop and mobile apps show nothing.

## Restore

After a server loss there is no web client, so restore is a command of `homespace-ctl`, run on a
fresh install with an empty database and storage root:

```
homespace-ctl backup list                       # runs in the bucket (from index/latest and the index files): date, files, size
homespace-ctl backup restore [--run <id>] [--tenant <id>] [--secret-file <file>]
homespace-ctl backup verify [--rebuild]         # every index entry has its object, sizes match
```

`restore`:

1. Refuses unless the database has no users and the storage root no blobs (the same "only into
   an empty location" rule the user wanted for the desktop restore).
2. Builds the snapshot of the chosen run (default the latest: its full index plus deltas) and
   prints what it will do: users, files, bytes, packs and objects to read, the storage class and,
   for `GLACIER` and `DEEP_ARCHIVE`, the retrieval time and an estimated cost.
3. For Flexible Retrieval and Deep Archive, sends a `RestoreObject` for every needed pack and
   object (tier `Standard` by default, `--bulk` for the cheapest), saves the progress in a local
   file and exits. Packing keeps these requests few. Running `restore` again checks which ones
   are ready and downloads those; it can be left in a cron or run by hand until done.
4. Creates the users (with no password: each gets a reset link, or signs in through the
   identity provider), their root folders, Lost & Found and recycle bin, then every folder.
5. Downloads each own object, and each pack once (or with ranged `GET`s when only some of its
   files are needed), decrypts each file when the backup is encrypted, checks its SHA-256,
   writes it into the storage root and inserts the node, keeping `modified_at`. Several in
   parallel; a file that fails is retried and finally reported, and the rest continue.
6. Prints a summary and writes it to the log of the new server as a run with
   `trigger = 'restore'`.

Because every run is kept, `--run` can pick any date back to the first backup. A restore of a
single user or folder into a running server (someone deleted a folder 40 days ago)
is a later phase: `restore --user ana --path /Photos/2025 --into "/Lost & Found/Restored"`, and the
admin panel could offer it, since the index gives everything needed.

## Testing

- `backup` crate against `object_store::memory::InMemory` and MinIO in CI: first full run,
  incremental run (new, changed, renamed, deleted, duplicate content), packing (files around the
  16 MiB limit, a pack closing at its size, ranged read of one entry), a full index every N runs,
  a run that fails halfway leaves `index/latest` alone and the next run reuses its finished packs,
  no request ever deletes, a changed bucket is detected, two runs never overlap.
- Restore round trip: back up a seeded server over several runs, restore the latest and an
  earlier run into an empty server, compare every user, path and hash. Refusal on a non-empty
  server.
- Encryption: round trip with and without a secret; a wrong secret is refused by `key_check`; a
  changed byte in an object fails authentication; a prefix with another setting is refused;
  object names do not contain plaintext hashes; a protected-folder file restores byte for byte.
- Web: the admin Backup tab with a fake API (Playwright, like the other admin pages).

## Phases

1. `backup` crate: bucket layout, encryption, packing, full and delta index, the run with
   `backup_runs` and `backup_content`, CLI
   `backup init`, `backup now`, `backup list`, `backup verify`.
2. Schedule in the server's jobs, admin API, web admin Backup tab and log.
3. `homespace-ctl backup restore` for a whole server, including Glacier retrieval.
4. Later: single user or folder restore into a running server, a database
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
5. **Pack sizes.** Own object from 16 MiB, packs of about 64 MiB, a full index every 30 runs.
   Good defaults?
6. **Growth.** Append only means the bucket never shrinks. Is that fine for good, or should a
   later, explicit admin action ("compact the backup", a new full backup into a new prefix) be
   planned?
7. **Default storage class.** `GLACIER_IR` (instant restore) or `DEEP_ARCHIVE` (cheapest, 12 to
   48 hours to restore)?
8. **Algorithm.** XChaCha20-Poly1305 only (the plan), or also offer AES-256-GCM as a choice?
   And accept passphrases (Argon2id) next to generated keys, or generated keys only?
9. **Object storage backend.** When the server itself already stores content in S3 (object storage
   plan), should the backup copy server-side between buckets when they are at the same provider?
