# Primary and secondary instances

> **Status (2026-11-30):** plan only. Second of two connected stories; the first is
> [sqlite.md](sqlite.md), so a small secondary such as a Raspberry Pi can run without Postgres.
> The open questions at the end need answers before phase 1.
>
> **Decided (2026-11-30):** the instances sync through Home Space's **own replication log**, not
> Postgres streaming replication, so Postgres and SQLite instances can mix. Failover is
> **manual**: `homespace-ctl cluster promote`; automatic failover with a witness stays a later idea.
> Replication is **asynchronous**: the primary never waits for a secondary. On rejoin, an old
> primary's files written after the failover point go to each owner's **Lost & Found** on the new
> primary; its other unreplicated changes are dropped.
>
> **Decided (2026-12-01):** secondaries stay **closed** to clients (`503 not_primary`), and login
> throttling stays **per instance**. Work starts with phase 0 (immutable blob ids), then phases 1
> and 2 together, since SQLite is done.
>
> **Decided (2026-12-01):** nothing depends on **nginx** (open question 5). It runs with the
> primary today but may move to a third machine or the Pi; at any time it points at one instance,
> and the operator repoints it after a promotion. Every other instance answers `503 not-primary`.
>
> **Status (2026-12-01):** phases 0 to 4 done, see [Phase 0 findings](#phase-0-findings),
> [Phases 1 and 2 findings](#phases-1-and-2-findings), [Phase 3 findings](#phase-3-findings) and
> [Phase 4 findings](#phase-4-findings). Left: transfers in flight, `content_unavailable`, and
> phase 5 (a witness for automatic failover).

## Phase 0 findings

**Done.** Content is stored at `blobs/<owner>/<blob_id>` and never renamed or overwritten.

- `nodes.blob_id` (files only) and `file_versions.blob_id` (`NOT NULL`); migration
  `postgres/0037_blob_ids.sql` and `sqlite/0002_blob_ids.sql` set `blob_id = id` for existing
  rows, so existing files keep their path. `BlobStore::open` moves version files from
  `versions/<owner>/<id>` into `blobs/<owner>/<id>` once and removes `versions/`.
- A new upload gets a fresh blob id when it is staged. Overwriting a file means the new version
  row takes the file's `blob_id` and the file gets the new one. A merge on move sets the
  destination's `blob_id` to the source's. `BlobOp` (archive, promote and remove as renames
  after the commit) is gone.
- Deleting returns the blob ids of the deleted files and versions (`DeletedNodes::blobs`, or
  `released_blobs` on a move). Their content is removed after the commit, but only for blobs
  that no row points at any more (`Db::unreferenced_blobs`).
- **Not done** from the object storage plan's step 1: the `blob_journal` table. A crash between
  the commit and the removal still leaves an orphaned file, as before. Replication does not need
  the journal: a secondary removes content when it applies the delete that drops the last
  reference.
- Transfer items (`transfers/<id>/<item>`) are not blobs yet. Send to device keeps working on
  one instance; replicating transfers in flight is left for later (they expire within days).

## Phases 1 and 2 findings

**Done.** A primary captures every change; a secondary on either backend loads a snapshot, then
follows the log and copies content. `homespace-ctl cluster init | add-secondary |
remove-secondary | join | status | leave`.

- **Capture** (`db/src/replication`). Triggers are installed by `cluster init` and again at
  each start of a primary, from the schema itself, so a migration needs nothing here. A
  standalone server has none and writes nothing to the log.
  - Postgres: one generic `replication_capture()` (`to_jsonb` of the row), deferred to commit.
    It takes the row lock on `replication_position`, so concurrent commits get gapless seqs in
    commit order and each transaction's entries sit together (tested with 8 parallel writers).
    `tx_id` is `txid_current()`.
  - SQLite: three generated triggers per table (`json_object` of the columns). `tx_id` is a
    counter that each `Tx` bumps when it begins; a statement outside a `Tx` shares the number of
    the transaction before it, which only makes a batch bigger.
  - Deletes log the whole old row, not only its key: a secondary may have lost the row to a
    cascade already and still needs its owner and blob.
- **Batches** never end inside a transaction: `log_entries` extends the last one to the next
  `tx_id`. A secondary applies a batch in one transaction.
- **Apply.** The target's own schema decides how each JSON value is bound (`value.rs`): dashed or
  hex UUIDs, `\x` or plain hex bytes, times with any offset, booleans as `true` or `1`, JSON and
  arrays as values or text. Upserts are `INSERT … ON CONFLICT (pk) DO UPDATE`. While applying,
  the journal and editor triggers skip (`homespace.replicating` on Postgres, a
  `change_device.replicating` flag on SQLite), so `node_changes` keeps the primary's seqs, and
  SQLite defers foreign keys to the commit. Postgres sequences (`node_changes.seq`,
  `tenants.id`) are moved past the copied ids after each batch.
- **Snapshot**: one read-only (repeatable read) transaction, tables parents first, `nodes` by
  depth, streamed as JSON lines. The secondary empties its replicated tables and loads it in one
  transaction.
- **Blobs**: after each batch the secondary queues the blobs it lacks; four fetchers copy them by
  id and keep them only if size and SHA-256 match the row. Deleted rows release their blobs once
  nothing points at them. After a restart or a snapshot, every referenced blob missing on disk is
  queued again, so no queue table is needed.
- **Roles**: `cluster_state` (local). A secondary answers every request with `503 not-primary`
  and `Retry-After: 5`, except `/api/v1/health`, `/api/v1/capabilities` and
  `/internal/cluster/*`. Background jobs and the search catch-up run only on a primary or
  standalone server. Roles set with `homespace-ctl` take effect on a running server within 2 s.
- **Transport**: `/internal/cluster/{hello,log,snapshot,blobs/{id}}` on the server's own port;
  bearer token per secondary (only its SHA-256 is kept, in `cluster_peers`), and both must run
  the same version (`x-homespace-version`). The log request waits up to 25 s for new entries.
- **Retention**: hourly on the primary, entries every secondary applied go, and any older than 7
  days. A secondary behind the oldest entry gets `410` and loads a new snapshot.
- **Tested**: Postgres to SQLite, SQLite to Postgres and SQLite to SQLite in `db` (every
  replicated row compared after snapshot and log); a real HTTP primary with a SQLite secondary in
  `cluster` (content, new versions, purges); and by hand with two server processes and
  `homespace-ctl`.

**Not done yet:**

- ~~The `join` checks of step 2~~ (done in phase 4). `join` checks the version and that the
  database has no accounts.
- Transfer items in flight (`transfers/<id>/`) are not copied; their rows are.
- The search index of a secondary is empty until it is promoted; the catch-up runs then
  (phase 3).

## Phase 3 findings

**Done.** `homespace-ctl cluster promote | switchover | rejoin`, epochs and fencing. Tested in
`db` (fence, promote, demote on both backends), in `cluster` over HTTP (switchover; failover with
an old primary that kept writing, its rejoin and Lost & Found), and by hand with two server
processes: a switchover under 60 concurrent uploads lost none of the 11 that were accepted, and a
failover saved the old primary's late file to Lost & Found.

- **Members** (`cluster_members`, replicated): every instance, the primary included, has a row
  with its token hash and URL. A secondary reports its URL when it signs in. Because the table
  replicates, a promoted secondary already knows every token: the others sign in to it with the
  token they have. How far each secondary got moved to `cluster_progress` (local), since it
  changes with every request and must not wake the log. `cluster_peers` is gone.
- **Epochs** (`cluster_epochs`, replicated): `init` writes epoch 1 from seq 1; `promote` writes
  the next epoch from the secondary's applied seq + 1, as the first entry of its new log. The log
  continues the seq numbering, so `node_changes` cursors and log positions stay valid.
- **Fencing is in the database.** `replication_position.fenced` makes the capture trigger raise,
  so a fenced primary commits no change to a replicated table, whatever the request guard's cached
  role says. On Postgres the fence takes the position row lock that every commit takes, so the
  seq it returns is final. The error reaches clients as `503 not-primary` (`DbError::Fenced`,
  recognised in the API's error response). The guard closes a fenced primary like a secondary.
- **Sentinel** (`cluster/src/sentinel.rs`): every 5 s each instance asks the others for
  `/internal/cluster/status` with its own token. A primary that sees a newer epoch fences itself;
  if its last seq is before the next epoch's `first_seq` (it wrote nothing the new primary lacks)
  and its secondaries have all it wrote, it becomes a secondary of the new primary from that seq.
  A secondary whose primary was replaced moves to the new one: from its applied seq if that is
  before the promotion point, otherwise from a snapshot; it first drains a fenced old primary that
  still has entries for it. Requests also carry `x-homespace-epoch`, so a primary that hears of a
  newer epoch fences at once. The decisions are a pure function (`judge`) with unit tests.
- **Switchover** runs on the target secondary: `POST /internal/cluster/handover` fences the
  primary and returns its last seq; the secondary waits until it applied that seq and copied
  every blob, then promotes. If it does not catch up in time, `POST /internal/cluster/resume`
  unfences the primary. A batch's blobs count as pending before its rows commit, so "applied and
  0 pending" never holds while content is missing.
- **Promote** refuses while the primary still answers (`--force` overrides) and warns about
  blobs not copied yet.
- **Rejoin**: an old primary finds the current primary among the members (or `--primary URL`),
  reads its own log from the next epoch's `first_seq`, and sends each file still present (not
  binned) to `POST /internal/cluster/recovered`, which puts it in the owner's Lost & Found under
  "Recovered from <name> <date>/<original path>". Then it becomes a secondary from a snapshot.
  After any snapshot a secondary removes the blobs no row points at. `rejoin` also resyncs a
  secondary that drifted.
- **Search** catches up whenever an instance starts taking writes, so a promoted secondary
  builds its index.

**Not done yet:**

- ~~The `join` checks of step 2~~ (done in phase 4).
- Transfer items in flight are not copied (unchanged).
- A cluster set up before phase 3 has no member row and no token for its primary: `leave` and
  `init` again (there are none outside development).
- The primary's view of a secondary's pending blobs is only as fresh as its last log request
  (up to 25 s); the secondary's own `status` is exact.
- Files an old primary wrote are recovered only while its log still holds them (7 days).

## Phase 4 findings

**Done.** The `join` checks, the admin page, the nginx example, and WebSockets that follow the
primary.

- **Shared configuration** (`cluster/src/settings.rs`, `app/src/cluster_settings.rs`): the
  primary's `hello` answer carries, per active tenant, SHA-256 fingerprints (salted with the tenant
  id and the setting's name) of the secrets key, the JWT secret and the OIDC settings that decide
  who signs in (issuer, client id and secret, required group, groups claim), the configured public
  URL in the clear, and the tenant mode. The secondary reads the same tenants' settings from its
  own environment and loads nothing while one differs: the follower records the error, so
  `cluster status` says, for example, "HOMESPACE_JWT_SECRET_2 differs from the primary's". The
  check runs each time a secondary signs in (every start and every new primary), not only at
  `join`, because the settings live in the environment and can change on either side.
- **Admin page**: the Server status tab gains a Cluster card when the server is in a cluster:
  this instance's name, role, epoch and address, and per other instance its address, state (in
  sync, catching up, out of touch after 2 minutes without a log request), changes behind, files
  to copy and last contact. `ServerStatus.cluster` (feature `cluster`, optional, so older servers
  simply show no card). Only the default tenant's admins see it, like the operator's other
  details. **No buttons**: secondaries are closed to clients, so the page is only ever served by
  the primary; a promote button would be unreachable exactly when it is needed, and a switchover
  needs the proxy repointed anyway (unless nginx lists every instance). Both stay
  `homespace-ctl` commands, which the card names.
- **WebSockets** close with 1013 ("not primary") as soon as their instance stops taking writes;
  clients reconnect, through the proxy to the new primary, and resync. Without this a client
  would stay connected to a fenced primary and hear of no change again.
- **nginx**: `docs/nginx/cluster.conf` lists every instance with
  `proxy_next_upstream error timeout http_503 non_idempotent`.

**Not done yet:**

- Transfer items in flight are not copied (unchanged).
- `content_unavailable`: after `promote` with blobs not copied yet, those files fail to download
  with 500, and nothing copies them later from another instance that has them.
- The e2e test of a desktop client syncing across a switchover.
- A cluster set up before phase 3 needs `leave` and `init` again (unchanged).

## Problem

One Home Space server holds everything on one disk. A disk failure means hours or days offline
and, without a backup, data loss. The user has a spare Raspberry Pi next to the N100 server and
wants it to be a live copy:

- in normal times the N100 is the **primary** and the Pi a **secondary** that keeps the same data;
- when the N100 fails, nginx is pointed at the Pi, and the Pi becomes primary;
- the repaired N100 joins as a secondary, syncs everything back from the Pi, is promoted again
  and nginx is pointed back;
- not locked to two machines: one primary and any number of secondaries.

## How it relates to other plans

| Plan | Relation |
|---|---|
| [sqlite.md](sqlite.md) | The Pi may run SQLite while the N100 runs Postgres, so replication has to work **between backends**. That rules out Postgres streaming replication as the only mechanism |
| Server backup to S3 (PR #143, `server-backup.md`) | Different job. Backup is off-site, append-only and point-in-time, for when every machine is lost or a mistake needs undoing. Replication is near-real-time and makes a failover take minutes, but copies deletes and mistakes too. Both are wanted; only the **primary** runs backups, and after a failover the new primary carries on with the same bucket and index |
| [object-storage.md](object-storage.md) | Its **immutable blob ids** make blob sync simple: a blob never changes after it is written, so a secondary copies each one once. Phase 0 here. With an S3 backend shared by all instances, blob sync is skipped and only the database replicates |
| [multi-tenancy.md](multi-tenancy.md) | The whole server replicates, every tenant. Each instance needs the same per-tenant env secrets |
| [protected-folders.md](protected-folders.md) | The server only has ciphertext and sealed names; they replicate byte for byte. Passkeys and security keys are bound to the domain (WebAuthn RP id), which stays the same because nginx serves both instances under it |
| [tailscale.md](tailscale.md) | A natural private link between instances, but not required |

## Summary of the proposal

| Piece | Choice |
|---|---|
| Mechanism | **Application-level replication log**: every committed database change is written, in the same transaction, to a `replication_log`; secondaries pull it in order and apply it. Works Postgres to SQLite and back |
| Blobs | Fetched by the secondary by blob id and verified by SHA-256, after the log entry that refers to them |
| Roles | One primary at a time, any number of secondaries. Secondaries accept no client traffic |
| Fencing | A cluster **epoch**: each promotion increases it; a node that sees a higher epoch stops writing |
| Failover | **Manual** by default: `homespace-ctl cluster promote` on the Pi. Automatic is not safe with two machines (see [Why not automatic](#why-not-automatic-failover)) |
| Switch back | `homespace-ctl cluster switchover --to n100`: planned, no data loss |
| nginx | Both instances as upstreams; secondaries answer `503`, so nginx sends traffic to whichever is primary without editing the config (optional, see [nginx](#nginx)) |
| Transport | HTTPS between instances, `/internal/cluster/*`, authenticated with a cluster secret |
| Lag | Asynchronous by default: the primary does not wait. A failover can lose the last seconds of writes |

## The replication log

### What is captured

A change log of rows, not of API calls: every insert, update and delete in a replicated table,
in commit order.

```sql
CREATE TABLE replication_log (
    seq        BIGINT PRIMARY KEY,    -- gapless, in commit order
    epoch      BIGINT NOT NULL,
    tx_id      BIGINT NOT NULL,       -- entries of one transaction apply together
    table_name TEXT NOT NULL,
    op         TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    row_data   JSONB NOT NULL,        -- the row as written, or as it was before a delete
    blob_id    UUID,                  -- content the secondary fetches, or may remove
    created_at TIMESTAMPTZ NOT NULL
);
```

- **Captured by triggers**, one per replicated table: `to_jsonb(NEW)` on Postgres, `json_object`
  on SQLite. Triggers cannot miss a write path, which a call in each `Db` method could. They are
  generated from one table list (`db/src/replication/tables.rs`), so a new table cannot be
  forgotten: a test fails when a table is neither replicated nor listed as local.
- **Commit order on Postgres**: the triggers are deferred to commit and take one advisory lock
  for the seq, as `node_changes` does today. SQLite has one writer, so order is free.
- **Values are portable**: UUIDs as text, times as RFC 3339 UTC, bytes as base64, so a row written
  by Postgres applies to SQLite and back. Each replicated table has a codec in Rust that turns the
  JSON into a typed upsert for the target backend.

### Which tables

| Replicated | Local to each instance |
|---|---|
| Users, identities, tenants and domains, nodes, versions, trash, shares, devices, sessions and refresh tokens, second factors, passkeys, protected folders and vault data, `node_changes` and `node_changes_pruned`, transfers, settings, quotas, backup settings and log | `replication_log` itself, cluster state, `search_entries` (each instance indexes its own copy), login attempts (throttling is per instance), resumable upload parts, pending OIDC logins |

Sessions and refresh tokens are replicated so users stay signed in after a failover.
`node_changes` is copied **with its seq numbers**, not regenerated, so the `/changes?since=`
cursors of desktop and mobile clients stay valid on the new primary and a failover does not force
every client to rescan. On apply, the journal triggers are switched off
(`session_replication_role = replica` on Postgres, a `replicating` flag row checked in the
trigger's `WHEN` on SQLite).

### Blobs

Content is not in the log; the log entry that adds a node or version names its blob id. The
secondary applies the row, queues the blob and fetches it from the primary
(`GET /internal/cluster/blobs/{id}`), checking size and SHA-256. A node whose blob has not arrived
yet is marked `content_pending` on the secondary, which only matters if it is promoted before the
download finishes: such files answer `503 content_unavailable` until the blob is copied from any
instance that has it (or the old primary comes back).

Today blobs live at `blobs/<user>/<node>` and a new version replaces the file at that path. With
mutable paths a secondary can copy the wrong generation of a file. **Phase 0** therefore adopts the
immutable `blob_id` from the object storage plan, which that plan needs anyway.

### Retention

The primary keeps the log until every registered secondary has applied it, up to a limit
(default 7 days or 10 GB). A secondary further behind is marked `stale` and needs a new snapshot.

## Roles and the epoch

```sql
CREATE TABLE cluster_state (        -- local, one row
    instance_id UUID NOT NULL,      -- made once, never changes
    name        TEXT NOT NULL,      -- "n100", "pi"
    role        TEXT NOT NULL CHECK (role IN ('standalone', 'primary', 'secondary')),
    epoch       BIGINT NOT NULL,
    primary_url TEXT,               -- for a secondary
    applied_seq BIGINT              -- for a secondary
);

CREATE TABLE cluster_epochs (       -- replicated: the history of promotions
    epoch      BIGINT PRIMARY KEY,
    primary_id UUID NOT NULL,
    first_seq  BIGINT NOT NULL,     -- where this epoch's log begins
    started_at TIMESTAMPTZ NOT NULL
);
```

- A server is `standalone` until a cluster is set up, which is today's behaviour exactly.
- Every log entry carries the epoch it was written in. A secondary refuses entries from an epoch
  lower than its own.
- Promoting a node raises the epoch and records where it began. Any instance that sees a peer
  with a higher epoch, including an old primary that comes back after a failover, switches itself
  to read-only and refuses writes. This is the fencing: an old primary cannot keep accepting
  writes once it has seen the new one. Every instance asks the others every 5 s, so an old
  primary sees the new one without anyone contacting it (see [Phase 3 findings](#phase-3-findings)).
- What a secondary does with client requests: everything answers
  `503 Service Unavailable` with problem type `not_primary` and a `Retry-After`, except
  `/health`, `/capabilities` and `/internal/cluster/*`. Clients already retry on 503; nothing
  client-side changes.
- Background jobs (pruning, change compaction, user deletion, search catch-up of the primary,
  scheduled backups) run only on the primary. Their effects replicate as row changes.

## Setting up a secondary

```
# on the N100 (standalone → primary)
homespace-ctl cluster init --name n100
homespace-ctl cluster add-secondary --name pi      # prints a one-time join token

# on the Pi (fresh install, empty database and storage)
homespace-ctl cluster join https://n100.lan:8443 --token … --name pi
```

`join`:

1. Checks the secondary is empty, and that both run the **same server version** (the schema must
   match; an upgrade upgrades the secondaries first, then the primary).
2. Checks the shared configuration matches by comparing key checks, not the keys: the secrets key
   (`HOMESPACE_SECRETS_KEY`), JWT secrets per tenant, OIDC settings, the public domain. A mismatch
   would make replicated sessions or sealed secrets unusable after a failover.
3. Takes a **snapshot**: the primary opens a repeatable-read transaction, notes the current seq
   `S`, and streams every replicated table as JSONL. The secondary loads it through the same
   codecs as the log.
4. Fetches every blob (parallel, resumable, bandwidth limit).
5. Tails the log from `S + 1` with a long poll, so lag is normally under a second.

## Failover: the primary is gone

1. The operator sees the N100 down (the Pi's admin page and `homespace-ctl cluster status` show
   "primary unreachable since 14:02, last applied seq 81 233, 0 blobs pending").
2. `homespace-ctl cluster promote` on the Pi: it raises the epoch, records `first_seq`, becomes
   primary, starts the jobs, and starts accepting writes.
3. nginx sends traffic to the Pi (by hand, or by itself, see [nginx](#nginx)). Clients reconnect;
   their sessions and change cursors still work.

The writes the N100 made after the Pi's last applied seq are not on the Pi. With asynchronous
replication that is the last second or so before the failure; if the N100 died with its disk, they
are gone either way.

## The repaired server rejoins

Two cases, detected from the epoch history:

- **Empty disk** (the usual case after a disk failure): an ordinary `cluster join` against the Pi,
  as above. Blobs come from the Pi.
- **Old data still there** (the N100 only lost power or network): it finds the Pi's higher epoch,
  stays read-only, and compares its own last seq with the new epoch's `first_seq`. Anything it
  wrote after that point never reached the Pi and conflicts with what the Pi has done since.
  `cluster rejoin` drops the database, keeps the blob files whose ids still exist (so only missing
  content is copied), and re-runs the snapshot. What happens to its unreplicated writes is open
  question 4; the plan exports the files among them into each owner's **Lost & Found** on the new
  primary before resyncing, so no file a user uploaded is silently lost.

## Switching back: planned, without loss

```
homespace-ctl cluster switchover        # on n100, the secondary that takes over
```

1. The current primary (the Pi) turns read-only: writes answer `503 not_primary` for a few seconds.
2. `n100` waits until it has applied the last seq and has no pending blobs.
3. `n100` promotes itself (new epoch); the Pi sees it and becomes a secondary of it.
4. nginx is pointed at `n100`.

The same command makes any secondary the primary, so with three machines any of them can take
the role. Nothing is tied to two.

## nginx

Two ways:

- **By hand** (what the user described): change the upstream and reload nginx.
- **By itself**: list both instances, and let the 503 of the secondary move traffic:

  ```nginx
  upstream homespace {
      server n100.lan:8080 max_fails=1 fail_timeout=5s;
      server pi.lan:8080   max_fails=1 fail_timeout=5s;
  }
  proxy_next_upstream error timeout http_503 non_idempotent;
  ```

  A secondary answers every client request with 503, so nginx always ends up at the primary.
  Uploads need `non_idempotent` because the secondary never processes a request it answers with
  503. `docs/nginx` gets this example. nginx itself must then not run on the N100, or it fails
  with it (open question 5).

## Why not automatic failover

Automatic promotion needs a majority to agree the primary is gone. With two machines there is
none: if the network between the N100 and the Pi breaks while both are up, each would think the
other failed, and both would take writes (split brain). The plan keeps promotion manual. A third
small witness (a container on the router, a VPS) could make automatic failover safe later
(phase 5).

## Admin and API

- Admin page **Cluster** (web): this instance's role and epoch, the other instances with their
  lag in seqs, pending blobs, last contact. No buttons, see [Phase 4 findings](#phase-4-findings).
- `features.rs` gains `CLUSTER` ("Primary and secondary instances") in `ALL`, since the admin
  API and the `not_primary` problem type are new. No client `REQUIRES` it.
- `docs/api-errors.md` gains `not-primary` (done) and `content-unavailable` (not yet).
- `/internal/cluster/*` (log, snapshot, blobs, epoch, handshake) is server to server, versioned
  by the server version, and refused unless the cluster secret matches.

## Testing

- Two and three instances in one test process (two Postgres databases, or Postgres and SQLite):
  writes on the primary appear on the secondaries, including `node_changes` seqs; blobs arrive and
  verify; a secondary answers 503.
- Cross-backend: Postgres primary to SQLite secondary and back after a switchover.
- Failover: kill the primary mid-stream, promote, write, bring the old primary back with its data:
  it fences itself, `rejoin` resyncs, and its unreplicated files end up in Lost & Found.
- Switchover loses nothing under concurrent uploads.
- `replication_tables` test: every table is replicated or explicitly local.
- e2e: a desktop client keeps syncing across a switchover without a rescan.

## Phases

0. ~~**Immutable blob ids** (from [object-storage.md](object-storage.md)).~~ Done.
1. ~~Replication log, triggers and codecs on Postgres; snapshot and tail to a secondary on
   Postgres; read-only secondary; `cluster init`, `add-secondary`, `join`, `status`.~~ Done.
2. ~~SQLite secondaries (needs [sqlite.md](sqlite.md) phase 3).~~ Done, together with 1.
3. ~~`promote`, epochs and fencing, `switchover`, `rejoin` with Lost & Found export.~~ Done.
4. ~~Admin Cluster page, nginx example, docs.~~ Done, with the `join` checks.
5. Later: a witness for automatic failover.

## Open questions

1. ~~**Mechanism.**~~ Decided: own replication log.
2. ~~**Failover.**~~ Decided: manual promote.
3. ~~**Lag.**~~ Decided: asynchronous.
4. ~~**Writes the old primary made after the failover point.**~~ Decided: files to Lost & Found,
   the rest dropped.
5. ~~**nginx.**~~ Decided: nothing depends on it. It points at one instance at a time and is
   repointed (or moved, even to the Pi) by hand after a promotion.
6. ~~**Secondaries for reading.**~~ Decided: closed to clients.
7. ~~**Login throttling.**~~ Decided: per instance.
