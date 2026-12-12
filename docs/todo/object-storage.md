# Object storage backends: S3 and Azure Blob

## Problem

All file content lives on the local disk under `HOMESPACE_STORAGE_ROOT`
(`server/crates/files/src/store.rs`). The server can only hold as much as that disk, the disk has
to be backed up separately from the database, and moving the server means moving the data.
Object storage (Amazon S3 and S3-compatible services such as MinIO, Cloudflare R2, Backblaze B2,
Hetzner Object Storage, or Azure Blob Storage) is cheap, grows without limit, is replicated by
the provider, and lets the server run on a small machine.

The operator should be able to choose where content is stored. The local file system stays the
default, so nothing changes for existing installs.

**Decided:** one backend for the whole server, set by the operator through the configuration.
Users do not bring their own buckets. That would need encrypted credentials in the database, a
settings UI, per-user migration, and copying files between backends when they move between users
(send-to-device, future sharing copies). It can still be added on top later.

## What is stored today

Content is already immutable and addressed by id: `nodes.blob_id` and `file_versions.blob_id`
point at `blobs/<owner>/<blob_id>`, which is never renamed, and overwrites and merges only change
which row points at which blob (migration `0037_blob_ids.sql`). `BlobStore` is the only code
that touches content:

| Use | Methods | Local implementation |
|---|---|---|
| Single-request upload | `stage`, `stage_copy`, `receive`, `commit`, `discard` | write `tmp/<id>`, hash while writing, `rename` into place |
| Resumable upload | `create_partial`, `append`, `partial_len`, `hash_partial`, `adopt_partial`, `remove_partial` | `uploads/<id>` grows with every chunk; offset = file length |
| Reading | `open_blob`, `has_blob`, `blob_path` | return a `tokio::fs::File` or a path |
| Delete | `remove`, `remove_user` | `remove_file`, `remove_dir_all` |
| Transfers | `link_into_transfer`, `commit_into_transfer`, `open_transfer_item`, `remove_transfer` | hard link (or copy) into `transfers/<id>/<item>` |
| Clean-up | `sweep`, `sweep_transfers` | list `tmp/`, `uploads/` and `transfers/`, remove old entries |

Two things in it do not carry over to object storage as they are:

1. **Append.** A resumable upload appends to a file and reads its length back as the offset.
   Objects are immutable; S3 multipart parts must be at least 5 MiB (except the last), and a part
   is all or nothing.
2. **`tokio::fs::File` and paths in the API.** Downloads (`api::support::download::ranged`
   seeks the file for `Range`), versions, the search indexer, share archives (`blob_path`),
   transfers (hard links) and the cluster's blob sync (`server/crates/cluster`) get a file
   handle or a path. They need a byte stream (with a range) instead.

## Proposal

### Blob journal

Deleting already removes a blob only once no row points at it (`Db::unreferenced_blobs`), but it
runs after the commit: a crash in between, or a failed delete (`"failed to remove blob"`, logged
and forgotten), leaves an orphaned blob. A crash between writing a blob and the commit that
references it does the same.

```sql
-- Content written but not yet referenced (an upload in flight), and content no longer referenced
-- (deleted, or replaced in a merge). A worker finishes both.
CREATE TABLE blob_journal (
    blob_id    UUID PRIMARY KEY,
    owner_id   UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    state      TEXT NOT NULL CHECK (state IN ('pending', 'delete')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

- Writing: insert a `pending` journal row, write the object, then the transaction that creates
  the node or version deletes the journal row. A crash in between leaves a `pending` row that the
  worker removes (with the object) after `HOMESPACE_UPLOAD_EXPIRY_HOURS`. No bucket listing is
  needed to find orphans.
- Deleting: the transaction that drops the last reference writes a `delete` row. The worker takes
  `delete` rows, checks that no `nodes`, `file_versions` or `transfer_items` row still
  references the blob, deletes the object, then the row. A failed delete is retried on the next
  run.
- Empty trash and purge write `delete` rows the same way.
- It needs a migration for both Postgres and SQLite (`server/migrations/postgres` and
  `server/migrations/sqlite`). It also makes deduplication by SHA-256 possible later (several
  rows, one blob), which the delete check already handles.

### Storage trait

`BlobStore` becomes a thin wrapper over a backend, chosen at start-up:

```rust
#[async_trait]
pub trait Backend: Send + Sync {
    async fn put(&self, key: &Key, body: ByteStream, limits: Limits) -> Result<Written>;   // size, sha256
    async fn get(&self, key: &Key, range: Option<Range<u64>>) -> Result<Blob>;  // size + stream
    async fn delete(&self, key: &Key) -> Result<()>;                            // missing = Ok
    async fn head(&self, key: &Key) -> Result<Option<u64>>;
    // Resumable uploads, see below
    async fn start_parts(&self, key: &Key) -> Result<PartsId>;
    async fn put_part(&self, key: &Key, parts: &PartsId, index: u32, chunk: Bytes) -> Result<PartTag>;
    async fn finish_parts(&self, key: &Key, parts: &PartsId, tags: &[PartTag]) -> Result<()>;
    async fn abort_parts(&self, key: &Key, parts: &PartsId) -> Result<()>;
}
```

- Build it on the [`object_store`](https://crates.io/crates/object_store) crate (Apache Arrow).
  One dependency covers local files, S3 and S3-compatible services, Azure Blob, Google Cloud
  Storage and an in-memory store for tests. Its `MultipartStore` trait exposes upload ids and
  part ids, so a multipart upload can be resumed after a restart. The alternative, the official
  `aws-sdk-s3` and `azure_storage_blob` crates, means two large SDKs and two code paths.
- Keep our own `LocalBackend` (today's code) for the local file system rather than
  `object_store::local`, so local installs keep `rename`-based atomic writes, the existing
  resumable-upload files and `fsync` behaviour.
- Object key: `blobs/<owner_id>/<blob_id>` under an optional prefix, the layout the local
  backend already uses.
- Reads return a `Blob { size, stream }`. `ranged` asks the backend for the range instead of
  seeking a file, for downloads, shares ([sharing.md](sharing.md)) and transfers.
- The search indexer reads through `tokio_util::io::SyncIoBridge` over the stream inside
  `spawn_blocking`, so the extractor still gets a `Read`. It already stops at
  `MAX_CONTENT_BYTES`; with a range request it fetches only that much.

### Uploads

- **Single request** (`POST /nodes`, `PUT /nodes/{id}/content`): stream into the backend while
  hashing and counting, as `stage` does now. Local: `tmp/` then `rename`. S3/Azure: a multipart
  upload (object_store's `WriteMultipart`) straight to `blobs/<owner>/<new blob_id>`; the object
  appears only when complete. Over the size limit or on error, abort it.
- **Resumable** (`/uploads`, [chunked-upload.md](../chunked-upload.md)): each chunk becomes one
  part.
  - New columns on `uploads`: `blob_id`, `parts_id` (the backend's multipart id), and a
    `upload_parts (upload_id, index, offset, size, tag)` table.
  - A part is all or nothing, so a chunk is buffered (memory up to the chunk size, or a spool file
    in `HOMESPACE_STAGING_DIR`) and sent with `put_part` only when it has fully arrived. An
    interrupted chunk is dropped and the offset stays at the last whole part. The protocol already
    tells the client the offset, so clients do not change.
  - S3 parts must be at least 5 MiB except the last. `HOMESPACE_UPLOAD_CHUNK_BYTES` must be at least
    5 MiB with an S3 backend (checked at start-up), and a non-final chunk smaller than that is
    refused with 409 and the current offset.
  - The SHA-256 can no longer be rebuilt by reading the partial file (`hash_partial`), because
    S3 parts cannot be read before completion. Store the hasher state after each part (`sha2`
    0.11 implements `digest::SerializableState`, about 100 bytes) in `uploads.hash_state`. This
    also removes the re-read after a restart on the local backend.
  - Expiry and cancel call `abort_parts`. Also set a bucket lifecycle rule ("abort incomplete
    multipart uploads after 2 days") as a safety net; the README documents it.

### Configuration

| Setting | Meaning |
|---|---|
| `HOMESPACE_STORAGE` | `local` (default), `s3`, `azure` |
| `HOMESPACE_STORAGE_ROOT` | Local backend: as today |
| `HOMESPACE_STORAGE_URL` | `s3://bucket/prefix` or `az://container/prefix` |
| `HOMESPACE_S3_ENDPOINT`, `HOMESPACE_S3_REGION`, `HOMESPACE_S3_ACCESS_KEY_ID`, `HOMESPACE_S3_SECRET_ACCESS_KEY` (+ `_FILE`) | S3; the endpoint is for MinIO, R2, Hetzner and others; path-style addressing switch |
| `HOMESPACE_AZURE_ACCOUNT`, `HOMESPACE_AZURE_ACCESS_KEY` or `HOMESPACE_AZURE_SAS` (+ `_FILE`), or managed identity | Azure |
| `HOMESPACE_STAGING_DIR` | Spool for chunk buffers; defaults to a temp dir |

- Secrets take a `_FILE` variant like `HOMESPACE_JWT_SECRET_FILE`, for Docker/Podman secrets.
  The standard `AWS_*` and `AZURE_*` variables are also honoured, so instance roles work.
- At start-up the server writes, reads and deletes a small probe object, and refuses to start
  with a clear message when the bucket is unreachable or the credentials lack a permission.
- `GET /capabilities` gains nothing the clients need; the backend is an operator choice. The
  admin panel ([admin-panel.md](admin-panel.md)) can show it.

### Interaction with other features

- **Send to device** ([../send-to-device.md](../send-to-device.md)): a file sent from the tree is
  hard-linked into `transfers/<id>/<item>` (`BlobStore::link_into_transfer`), which only works on
  a local disk. With a remote backend, `transfer_items.blob_id` references the node's current
  blob instead; the journal's delete check keeps it alive until the transfer finishes. Local
  items upload into a new blob like any upload, and the `transfers/<id>/` directory is no longer
  needed.
- **Storage limits** ([storage-limits.md](storage-limits.md)): `statvfs` free space
  (`BlobStore::disk_space`) only means something for the local backend. S3/Azure report none, so
  a free-space reserve is skipped there and the UI shows usage only (sum of `size` from the
  database, which already counts versions and the bin). Per-user quotas work the same on every
  backend.
- **Search**: content extraction reads through the backend (see the trait). Re-indexing
  everything on S3 downloads every indexed file once; `homespace-ctl search reindex --all` warns
  about that.
- **Sync, changes, devices, auth**: not affected; they only touch the database.

### Moving existing data

- `homespace-ctl storage migrate --to <url>`: copies every blob referenced by `nodes` and
  `file_versions` from the configured backend to the target, verifies size (and SHA-256 for
  nodes), and prints a summary. It is resumable (skips objects whose size already matches) and
  works while the server runs; a final run with the server stopped picks up the last changes.
  The operator then switches `HOMESPACE_STORAGE` and restarts. The old data is left in place
  until the operator deletes it.
- `homespace-ctl storage verify`: lists blobs referenced in the database that are missing in the
  backend, and objects in the backend that nothing references.

### Download path

The server streams content from the backend to the client. That keeps authorisation, `Range`,
`Content-Disposition` and the device tagging in one place, and works behind any proxy. Later, an
optional `HOMESPACE_STORAGE_REDIRECT=true` can answer large downloads with a 302 to a short-lived
pre-signed URL (S3 presigned GET, Azure SAS), which saves the server's bandwidth. Uploads stay
proxied, because the server must hash and count the bytes.

### Testing

- Unit tests of `FileService`, uploads and search run against `object_store::memory::InMemory`
  and against `LocalBackend`, through one shared test suite for the trait.
- Integration tests against MinIO and Azurite (the Azure emulator) in a `compose.yaml` profile
  (`podman compose --profile storage run --rm test`), skipped when the services are not up.
- Fault tests: a crash between put and commit leaves a `pending` row that the worker cleans up;
  a failed delete is retried; a resumed upload after a restart produces the right SHA-256.

### Steps

1. The blob journal on the local backend: migration, `pending` and `delete` rows, the journal
   worker next to `expire_uploads`.
2. The `Backend` trait, `LocalBackend` from today's code, a `Blob` stream for every reader of
   `open_blob` and `blob_path`, and `ranged` on the stream.
3. Resumable uploads on parts: `upload_parts`, persisted hash state, chunk buffering.
4. `object_store` S3 and Azure backends, configuration, start-up probe, MinIO/Azurite tests.
5. `storage migrate` and `storage verify` commands.
6. Docs: a `docs/object-storage.md` with set-up for AWS, MinIO, Hetzner and Azure (bucket
   policy, lifecycle rule, backups), settings in the README, `compose.yaml` and
   `server/.env.example`.
7. Later: pre-signed download redirects, deduplication by SHA-256.

## Open questions

- **Encryption**: rely on the provider's server-side encryption (SSE-S3/SSE-KMS, Azure default
  encryption), or add server-side encryption with our own key so the provider never sees
  plaintext? Our own key breaks pre-signed downloads and makes losing the key fatal.
- **Pre-signed downloads**: worth it at all for a home server? They bypass the server's
  bandwidth but expose the bucket host to clients and need CORS on the bucket for the web client.
- **Google Cloud Storage**: `object_store` supports it for free; offer it or only S3 and Azure?
- **Local cache**: keep a size-limited local cache of recently read blobs (thumbnails, search
  re-index) in front of a remote backend, or not until needed?
