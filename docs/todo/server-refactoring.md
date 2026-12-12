# Server clean-up and refactoring

The clean-up of `server/crates/*` and the error types in `shared/protocol` is done apart from the
items below, each waiting on something outside it. Each finding keeps its ID so a PR can say which
ones it closes ("closes D8"). Size is the usual S/M/L. Line counts are production lines
(everything before `#[cfg(test)]`).

## Ground rules

These are the rules the findings are measured against. New code follows them.
`server/clippy.toml` and `server/scripts/check-file-length.sh` check the first one in CI.

1. **File length.** A production section over **500 lines** is split. **300–500** is on the watch list:
   do not grow it, split it the next time it is touched. A unit-test module over ~300 lines moves to
   its own file (`foo/tests.rs`).
2. **One public type per file**, plus its `impl`s. A small private helper type used in one place
   may stay next to its only user. Anything public, reused elsewhere, or with its own methods gets
   its own file.
3. **Layers.** `api` parses, validates, authorizes the caller, calls **one** service method and
   maps the result to HTTP. Services own the rules and the side effects. `db` stores and loads. It
   has no policy and no domain errors.
4. **Errors.** Every error response is `application/problem+json` (RFC 9457). Each error has one
   problem type and one status code (`protocol::AsProblem`).
5. **KISS.** No error smuggled through `io::Error` and downcast later. No `Option<Option<T>>`. No
   clever iterator chains where a loop reads better. Add traits only where a second implementation
   is actually planned. Today that is the blob store (`object-storage.md`).

## Open findings

| ID | Size | Where | Finding |
|---|---|---|---|
| F5 | S | `protocol::Problem` | Second release of the error format change. The server still sends the old `error` and `message` members next to `code` and `detail`. `api-client` and the web upload already read `code()`/`detail()`. Drop the old members once the clients in use read the new ones; removing them breaks older clients (see `docs/versioning.md`). |
| D8 | S | `shares/src/owner.rs` (`ShareService`) | The service still receives the request types of the wire (`CreateShare`, `UpdateShare`). Fine while the API is the only caller; give it its own input type when a second caller appears. |
| D6 | M | `files::BlobStore` | No abstraction where one is planned. Moved to [object-storage.md](object-storage.md): its `Backend` trait (`put`/`get`/`delete`/parts under immutable blob ids) replaces the trait this item asked for, starting with the step that returns a byte stream (`Blob { size, stream }`) instead of a file handle. Until then, no trait (KISS). |
| L7 | S | `api/src/routes/shares.rs` (153) | Owner routes and `/public/shares` routes go in separate files. |
| L12 | S | `api/src/routes/nodes.rs` (259) | The versions routes (`list_versions`, `download_version`, `delete_version`) go to `routes/versions.rs`. |

**Integration tests:** `api/tests/vault.rs` 1146, `shares.rs` 996, `transfers.rs` 956, `oidc.rs` 873,
`trash.rs` 745, `webauthn.rs` 680, `uploads.rs` 626. Split them into a folder per feature
(`tests/shares/{links,users,public}.rs`), one file per scenario group.

**Watch list (300–500):** `cluster/serve.rs` 477, `db/trash.rs` 455, `ctl/install/wizard.rs` 435,
`db/shares.rs` 432, `ctl/commands/cluster.rs` 422, `db/vaults/protections.rs` 419,
`db/replication/state.rs` 412, `db/devices.rs` 393, `auth/service.rs` 393, `db/transfers.rs` 389,
`auth/sessions.rs` 380, `db/second_factors.rs` 373, `app/tenants.rs` 364,
`auth/service/webauthn.rs` 357, `files/transfers.rs` 347, `db/sessions.rs` 343,
`ctl/install/render.rs` 326, `auth/service/second_factor.rs` 318, `db/vaults/unlockers.rs` 317,
`db/schema_parity.rs` 316, `db/replication/apply.rs` 315, `api/routes/auth.rs` 313,
`db/nodes/writes.rs` 301.
