# Primary and secondary instances

## Problem

A primary and any number of secondaries keep the same data through Home Space's own replication
log (`server/crates/db/src/replication`, `server/crates/cluster`), so a Raspberry Pi next to the
N100 can take over when the N100's disk fails. Promotion is manual (`homespace-ctl cluster
promote | switchover | rejoin`), replication is asynchronous, and secondaries answer clients with
`503 not-primary`. What is left are the gaps around content that has not been copied yet, a
size limit on the log, some tests, and automatic failover.

## Content not copied before a promotion

After `promote` with blobs not copied yet (`promote` warns about them), those files fail to
download with 500, and nothing copies them later. Instead:

- A node whose blob has not arrived is `content_pending` on the secondary. After a promotion such
  files answer `503 content-unavailable` until the blob is copied from any instance that has it
  (or the old primary comes back).
- `docs/api-errors.md` and `shared/protocol/src/problem_type.rs` gain `content-unavailable`.

## Transfers in flight

Transfer rows replicate, but their items (`transfers/<id>/<item>` in `BlobStore`) are not blobs
and are not copied. A transfer sent before a failover can't be downloaded from the new primary.
They expire within days, so this is a small gap; copying them like blobs (or making them blobs)
closes it.

## Log retention

The primary drops log entries every secondary applied, and any older than 7 days
(`LOG_RETENTION` in `server/crates/cluster/src/lib.rs`). The plan also caps the log's size
(default 10 GB), so a secondary that is away for a while can't fill the primary's disk; a
secondary behind the pruned log already gets `410` and loads a new snapshot.

## Testing

The cluster tests (`server/crates/cluster/src/tests.rs`) run one primary and one secondary.
Still missing:

- Three instances: writes reach both secondaries, and after a promotion or switchover the other
  secondary follows the new primary.
- Switchover loses nothing under concurrent uploads, as an automated test (so far checked by hand
  with two server processes).
- Cross-backend over HTTP: Postgres primary to SQLite secondary and back after a switchover (the
  backend pairs are covered in `db` for snapshot and log only).
- e2e: a desktop client keeps syncing across a switchover without a rescan.

## Automatic failover

Automatic promotion needs a majority to agree the primary is gone. With two machines there is
none: if the network between the N100 and the Pi breaks while both are up, each would think the
other failed, and both would take writes (split brain). A third small witness (a container on the
router, a VPS) could make automatic failover safe later. The sentinel
(`server/crates/cluster/src/sentinel.rs`) that already polls every instance every 5 s is where
the witness's vote would come in.
