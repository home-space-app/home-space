# Optional upload limit, free-space check and storage usage

`GET /api/v1/storage` already returns the user's usage (files, versions, recycle bin) and the
disk's total and available bytes (`protocol::Storage`, `statvfs` on Unix), the web client shows
it in the sidebar and in Settings, and per-user quotas are enforced (507 `quota-exceeded`). What
is left: the upload limit is still on by default, there is no free-space reserve or disk check on
upload, the desktop and mobile clients don't show usage, and no client warns before an upload that
will not fit.

## Problem

`HOMESPACE_MAX_UPLOAD_BYTES` defaults to 10 GiB (`server/crates/app/src/config.rs`), so a file over
10 GiB is refused even when the disk has room. The limit dates from single-request uploads. Chunked
uploads (`docs/chunked-upload.md`) no longer need it to keep requests small. It also protects the
disk badly: many files below the limit can still fill it.

## Proposal

### Optional upload limit

- `max_upload_bytes: Option<u64>` in the config, in `files::FilesConfig` / `ContentStore`, and in
  `protocol::ServerConfig` (the admin page shows it). When it is unset, there is no per-file limit.
- When it is set, it is still checked against `size` when a chunked upload starts, and while a
  single-request upload streams.
- Remove the default from `compose.yaml`, `server/.env.example`, the README,
  `docs/chunked-upload.md` and `homespace-ctl install` (`defaults::MAX_UPLOAD_BYTES` in
  `server/crates/ctl/src/install/plan.rs`), and document "unset means no limit".

### Free-space check

- Read the free space of the filesystem that holds `HOMESPACE_STORAGE_ROOT` (`BlobStore::disk_space`
  already does, for `/storage`).
- Add `HOMESPACE_MIN_FREE_BYTES` (e.g. 1 GiB) as a reserve that uploads may not use, so the
  database and the OS keep some room.
- `POST /uploads`: refuse with 413 (or a new `InsufficientStorage` / 507 code) when
  `size - offset` would go past the reserve. Unfinished uploads have already claimed space for
  their remaining bytes, so subtract it too. Clients then fail at once, not at 95%.
- Single request (`POST /files`, `PUT /files/{id}/content`): the size is unknown up front, so
  `BlobStore::stage` checks free space every few MiB while writing and stops at the reserve.
- `PATCH /uploads/{id}`: check before appending, in case the disk filled up since the upload
  started.

### Storage usage in the clients

- `GET /api/v1/storage` gains `max_upload` (the limit when one is set), and its `disk.available`
  becomes the bytes left after the reserve.
- Desktop (`clients/desktop`) and mobile (Android, iOS): the same figures as the web client, in
  the browser view and the settings (`client_core::storage::usage_summary` already formats them).
- Before uploading, the clients compare the selected files' total size with the free space and
  warn before sending anything.

## Open questions

- Blobs are not deduplicated across users today. If they ever are, "used" per user and the space
  actually taken on disk will differ.
