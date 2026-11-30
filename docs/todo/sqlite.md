# SQLite next to Postgres

> **Status (2026-11-30):** phases 1 (spike), 2 (split), 3 (port) and 4 (ship) done, see
> [Phase 1 findings](#phase-1-findings), [Phase 2 findings](#phase-2-findings),
> [Phase 3 findings](#phase-3-findings) and [Phase 4 findings](#phase-4-findings). It is
> the first of two connected stories; the second, primary and secondary instances that keep the
> same data, is [replication.md](replication.md).

## Problem

The server runs well on an N100 box with Postgres. A spare Raspberry Pi should run a second
instance as a disaster-recovery copy ([replication.md](replication.md)). A Pi can run Postgres,
but a second server process, its memory and its writes to an SD card or a USB disk are a lot for
a machine that mostly waits. SQLite is a file next to the storage root: no service, little memory,
backups are a file copy.

Postgres stays the main database. Nothing it does today is given up: full-text search with
`tsvector`, triggers, row locks, advisory locks and arrays keep working as they are. SQLite is an
**added** backend, chosen per server by `DATABASE_URL`.

## What the user asked for

- Add SQLite support. The database is already behind its own crate (`server/crates/db`).
- Keep Postgres and its strengths. Prefer **adding** ANSI SQL queries and tables over converting
  the current Postgres code.
- Use sqlx, which has both drivers.

## Where the code depends on Postgres today

Measured on `main` (0.15.2): 36 migrations (about 940 lines), 303 `sqlx::query*` calls in the
`db` crate, `PgPool` re-exported from `db` and used by about 30 test files in other crates.

| Postgres feature | Where | SQLite answer |
|---|---|---|
| `UUID`, `TIMESTAMPTZ`, `BYTEA`, `BIGSERIAL` | Every table | `BLOB` (16 bytes) for UUIDs, fixed-width UTC `TEXT` for times (see [findings](#phase-1-findings)), `BLOB`, `INTEGER PRIMARY KEY AUTOINCREMENT` |
| `RETURNING`, `ON CONFLICT … DO UPDATE`, `WITH RECURSIVE`, `IS NOT DISTINCT FROM` | 37, 9, 13, many | SQLite 3.35+ has them all (`IS` for `IS NOT DISTINCT FROM`); **shared** |
| `now()`, `interval '…'` arithmetic | Defaults, 7 queries | Bind times computed in Rust; **shared** (better for tests too) |
| `= ANY($1)` with a bound array, `unnest` | 24 + 3 queries | `IN (SELECT value FROM json_each($1))` with a JSON array; **per backend** |
| `DISTINCT ON` | 2 (changes, duplicates) | `ROW_NUMBER() OVER (PARTITION BY …)`, which both support; rewrite as **shared** |
| `SELECT … FOR UPDATE` | 15 (locks on the tree) | SQLite has one writer; write transactions start with `BEGIN IMMEDIATE`, so the lock is the transaction. **Per backend**, hidden behind `Tx` |
| `pg_advisory_xact_lock` | Change journal trigger, protected folders | Not needed: one writer already serialises. **Per backend** |
| `plpgsql` triggers (`record_node_change`, `record_node_editor`) | Migrations 0005, 0011, 0012 | SQLite `AFTER` triggers with the same effect. Not deferrable, but with one writer the seqs are in commit order anyway |
| `in_protected_folder()` SQL function | Migration 0032, `unprotected!` macro | SQLite cannot define functions in SQL. The macro expands to the same recursive CTE inline for SQLite |
| `tsvector`, `GIN`, `ts_rank`, `to_tsvector('simple', …)` | `search_entries`, `db/src/search.rs`, `search` crate | An FTS5 virtual table with `bm25()` ranking; **per backend** (see [Search](#search)) |
| Generated column (`tsv`) | `search_entries` | Not needed with FTS5 |
| `gen_random_uuid()` defaults | 2 migrations | Ids are made in Rust already for new rows; drop the default on SQLite |

So most queries are already ANSI SQL, or become ANSI with small rewrites that make the Postgres
version no worse. The real differences are few and clustered: locking, arrays, search, triggers.

## Proposal

### One `Db`, two backends, one SQL text where possible

```
server/crates/db/
  src/
    lib.rs            # Db, DbError, models: the public API, unchanged for callers
    backend.rs        # enum Pool { Postgres(PgPool), Sqlite(SqlitePool) }, Tx, Conn
    sql/              # shared ANSI queries, one module per area (nodes, users, shares, …)
    pg/               # Postgres-only queries: arrays, FOR UPDATE, tsvector, advisory locks
    sqlite/           # SQLite-only queries: json_each, BEGIN IMMEDIATE, FTS5
  Cargo.toml          # both drivers, always built (see findings)
server/migrations/
  postgres/           # today's 0001…0036, moved, contents unchanged
  sqlite/             # 0001_baseline.sql = today's schema, then one file per later change
```

- `Db` stays the only thing other crates see. Its methods keep their signatures. Inside, a
  method runs a shared query on whichever pool it has, or calls the backend module when the SQL
  differs.
- A small macro does the dispatch, so a shared query is written once:

  ```rust
  let node = on_pool!(self, |pool| sqlx::query_as::<_, Node>(sql::nodes::GET)
      .bind(id)
      .bind(owner)
      .fetch_one(pool)
      .await)?;
  ```

  It expands to a `match` with the same body for both arms, so each arm is checked against its
  own driver at compile time.
- Placeholders stay `$1, $2, …`: sqlx's SQLite driver maps `$N` to argument N (to confirm in the
  phase 1 spike; if not, the shared SQL uses a `sql!` macro that writes `?N` for SQLite).
- `sqlx::Any` is **not** used: it has no UUID, time or array types and would drop the typed binds
  the Postgres code relies on.
- `Tx` wraps either `Transaction<Postgres>` or `Transaction<Sqlite>`. Its lock steps
  (`lock_node`, `lock_subtree`) are `FOR UPDATE` on Postgres and nothing on SQLite, where the
  transaction began with `BEGIN IMMEDIATE`.
- Models (`Node`, `User`, …) derive `FromRow`, which works for both rows. `NodeKind`,
  `SharePermission` and the other enums are stored as `TEXT` already and encode the same way.

The Postgres queries that stay Postgres-only are not rewritten: they move into `pg/` as they
are. The work for SQLite is writing their counterparts in `sqlite/`, not changing Postgres.

### Choosing the backend

```
DATABASE_URL=postgres://homespace@db/homespace     # as today
DATABASE_URL=sqlite:///var/lib/homespace/homespace.db
```

- The scheme decides. `Db::connect` runs the migrations of that backend.
- SQLite opens with `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`,
  `busy_timeout=5000`. One pool of 1 connection for writes, one of N for reads, so readers never
  wait on the writer and writers queue instead of failing with `SQLITE_BUSY`.
- The database file should sit on the same disk as the storage root, not on the SD card
  (`homespace-ctl` warns when it is under `/boot` or on `mmcblk*`).
- `homespace-ctl install` asks "Postgres (recommended) or SQLite (small machines)" and, for
  SQLite, leaves the Postgres container out of the compose file.

### Migrations

- Each backend has its own migration folder and its own `_sqlx_migrations` table.
- The SQLite folder starts with one baseline that creates today's whole schema (migration 0036).
  From then on, every schema change is **two files**, one per folder, in the same PR.
- A test, `schema_parity`, migrates both and compares tables, columns (name, nullability, kind
  mapped to a common set), primary keys, foreign keys and unique indexes, so a change that only
  touches one backend fails CI. Search tables and triggers are listed as known differences.
- No Postgres-to-SQLite (or back) conversion of a live server in phase 1. Moving a server between
  backends is the replication story's snapshot and apply (open question 3), which works across
  backends by design.

### Search

| | Postgres (unchanged) | SQLite |
|---|---|---|
| Table | `search_entries` with `name_tsv`, `content_tsv`, generated `tsv`, GIN index | `search_entries` (node, owner, provider, hash) plus `search_fts` FTS5 table (`name`, `content`), `tokenize = 'unicode61 remove_diacritics 2'` |
| Query | `websearch_to_tsquery('simple', …)`, `ts_rank` with name weight A, content B | FTS5 `MATCH` with the same terms quoted, `bm25(search_fts, 10.0, 1.0)` for the name/content weights |
| Prefix | `:*` | `"term"*` |

`search/src/terms.rs` builds the query from the user's text today. It gets a second output, FTS5
syntax, next to the tsquery one. Results will rank a little differently; the search tests check
membership and name-before-content order, not exact scores.

### Change journal

`node_changes` (client cursors for `GET /changes`) keeps its Postgres triggers. SQLite gets:

```sql
CREATE TRIGGER nodes_record_insert AFTER INSERT ON nodes
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id, changed_at)
    VALUES (NEW.owner_id, NEW.id, (SELECT device_id FROM change_device), strftime(…));
END;
-- … the same for UPDATE (WHEN the row changed) and DELETE
```

The device that made a change is a transaction-local setting on Postgres (`set_config`); on
SQLite it is a one-row temp table `change_device` that `Tx` fills. Postgres defers the trigger to
commit so seqs follow commit order; SQLite does not need to, as only one write transaction runs
at a time.

### Tests

- The `db` crate tests run against both backends: a `#[db_test]` attribute (or a `rstest` case
  list) gives each test a fresh Postgres database and a fresh in-memory SQLite one.
- Crates that take a `PgPool` in tests (`auth`, `files`, `search`, `api`) switch to `Db` test
  helpers, so they also run on SQLite. SQLite tests need no service, so CI can run the whole
  server suite on SQLite in every PR and on Postgres as today.
- `schema_parity` as above.
- e2e: the web e2e suite once against a SQLite server.

## What does not change

- No endpoint, field or event changes, so no entry in `shared/protocol/src/features.rs`. Clients
  cannot tell the backends apart. The admin page's database card (`DatabaseInfo`) shows "SQLite
  3.x, 120 MB" instead of the Postgres version and size.
- Multi-tenancy, protected folders, shares and quotas work the same: they are plain tables.

## Phases

1. **Spike** (a few days): SQLite pool, baseline migration, `on_pool!`, ten representative
   queries (a node read, a tree move with locks, an array query, search) ported, to confirm the
   placeholder mapping and the type encodings.
2. **Split**: move Postgres migrations to `migrations/postgres`, `PgPool` out of the public API,
   tests onto `Db` helpers. No behaviour change; Postgres only. Mergeable alone.
3. **Port**: every query either shared or with a SQLite counterpart; triggers; search on FTS5;
   tests on both backends; `schema_parity`.
4. **Ship**: `homespace-ctl` install choice, docs, the admin database card, the SD card warning.

## Phase 1 findings

What the spike settled, and where it departs from the plan above.

**Done.** sqlx's `sqlite` feature is on. The Postgres migrations moved to `migrations/postgres`,
unchanged. `migrations/sqlite/0001_baseline.sql` creates the whole schema of 0036. `Db` holds a
`Backend` (Postgres pool, or SQLite reader and writer pools) and `DATABASE_URL` picks it. Ported
to both backends: user creation, node reads, `create_node`, `delete_node`, every `Tx` lock,
`insert_file`, `insert_folder`, `relocate`, and the change journal (`changes`,
`compact_changes`, `prune_changes`). Their tests run on both (`on_both_backends!`).

**Not ported yet.** Everything else. It goes through `Db::pg()?`, `Db::begin_pg()` or
`DbTx::postgres()?`, which return `DbError::Unsupported` on SQLite, so the rest of phase 3 is
searching for those three. At the end of the spike there are 149, 9 and 19 of them, against 29
`on_backend!` calls.

**How a query is written** (`db/src/backend.rs`):

- Same SQL on both: `on_backend!(self.backend.reader(), |pool| sqlx::query_as…(SQL)…)`. Use
  `reader()` or `writer()` on `Db`, or `tx.conn()` inside a transaction.
- Different SQL: `on_backend!(target, postgres: sql!(postgres), sqlite: sql!(sqlite), |conn,
  sql| …)`, with a small `macro_rules!` that builds the SQL text for each backend. The binds are
  written once.
- `= ANY($1)` becomes `in_ids!(postgres | sqlite, "$1")` with an `IdList` bind. Postgres gets a
  `UUID[]`, SQLite gets a JSON array of hex ids read through `unhex(value) FROM json_each($1)`.
- `FOR UPDATE` is added on Postgres only. On SQLite every write transaction is `BEGIN IMMEDIATE`
  on the single writer, so it is locked already.

**Decisions taken during the spike:**

1. **Times are fixed-width text.** sqlx writes an `OffsetDateTime` as RFC 3339 with the trailing
   zeros of the fraction dropped. Then `…:05Z` sorts after `…:05.5Z`, and comparisons and
   `ORDER BY` on the text are wrong. Every time bound on SQLite goes through `DbTime`, which
   writes `YYYY-MM-DDTHH:MM:SS.ffffffZ` (UTC, microseconds, like Postgres). Reading needs nothing,
   because sqlx parses it as RFC 3339. Each time column has a
   `CHECK (… GLOB '????-??-??T??:??:??.??????Z')` that refuses a time written any other way.
   Defaults use `strftime('%Y-%m-%dT%H:%M:%f000Z')`.
2. **Tables are `STRICT`**, so each column holds the type it declares. `BOOLEAN` becomes
   `INTEGER` with a 0/1 check, `TEXT[]` becomes JSON `TEXT` checked as an array, and `JSONB`
   becomes JSON `TEXT`.
3. **`now()` in SQL is bound from Rust** (`DbTime::now()`) in the shared queries. Postgres gets
   the app's clock instead of the transaction start, which is no worse.
4. **`edited_on` is written by the `INSERT`** itself, from the `Db` or `Tx` device. A SQLite
   `BEFORE` trigger cannot change `NEW`, and `RETURNING` does not see what an `AFTER` trigger
   changes. The Postgres trigger stays and writes the same value.
5. **The journal device** sits in a one-row table, `change_device`. A `Tx` for a device sets it
   at `BEGIN` and clears it before `COMMIT`. A temp table would not work, because a trigger in
   the main schema cannot read one.
6. **Unique names at the root.** SQLite has no `NULLS NOT DISTINCT`, so `nodes_unique_name`
   indexes `ifnull(parent_id, x'')`.
7. **`recursive_triggers` is on**, so that nodes deleted through `ON DELETE CASCADE` are
   journaled. The test `deleting_a_folder_journals_every_node_below_it` covers this.
8. **No cargo features.** Both drivers are always built, so CI and every developer run the SQLite
   tests too. The cost is compiling the bundled SQLite once (3.54, with FTS5).

**Risks for phase 3:**

- **One writer connection.** Code that holds a `Tx` and then calls a `Db` method that writes
  waits for the writer until the pool times out. Postgres allows that today. The `files` crate
  tests on SQLite will find these cases.
- **Name order.** `ORDER BY name` follows the database collation on Postgres (`en_US.utf8` in the
  container) and byte order on SQLite, so mixed case sorts differently. Either clients sort, or
  SQLite gets a collation.
- `unprotected!` (`in_protected_folder()`), search on FTS5 and the `TEXT[]` / JSON columns
  (`sessions.auth_methods`, `devices.client_requires`, WebAuthn state) are not touched yet.
- `schema_parity` is not written yet.

## Phase 2 findings

**Done.** No crate outside `db` sees a `PgPool` any more:

- `db` no longer re-exports `PgPool`, and `Db::from_pool` is crate-private (and only built for
  tests).
- Tests in `api`, `auth`, `files` and `search` are `#[db::test] async fn case(db: Db)`. The
  attribute comes from the new `db-macros` proc-macro crate and is re-exported by `db` behind its
  `testing` feature, which those crates enable in `[dev-dependencies]` only, so production builds
  don't carry it. Today it expands to the same sqlx test harness as `#[sqlx::test]` (a fresh
  Postgres database per test, migrated by `db`'s own `POSTGRES_MIGRATOR`).
- The raw SQL those tests ran against the pool (backdating sessions, expiring shares and
  transfers, counting rows, adding a tenant, refusing new devices, …) moved into
  `db::testing` helpers. Each is one place to give a SQLite version in phase 3.
- `db::testing::unreachable_db()` replaces the hand-built closed pool in the browser test.

**Left for phase 3:**

- `#[db::test]` runs each case on Postgres only. Phase 3 makes it also run on a fresh SQLite
  file, once the queries a crate's tests touch are ported, and replaces `db`'s internal
  `on_both_backends!`.
- The `db` crate's own tests still use `#[sqlx::test]` and `PgPool`. They are inside the crate,
  so they don't leak the pool, but they move to `#[db::test]` as their queries are ported.
- The `db::testing` helpers are Postgres SQL behind `pg()?`.

## Phase 3 findings

**Done.** Every query in `db` runs on both backends; `Db::pg()`, `Db::begin_pg()`,
`DbTx::postgres()` and `DbError::Unsupported` are gone. About 240 queries are one SQL text for
both, about 50 have a SQLite text next to the Postgres one (`on_backend!` with `postgres:` and
`sqlite:`), and about 20 places branch on the backend because the steps differ.

- **Tests.** `#[db::test]` turns `async fn case(db: Db)` into `case::postgres` and
  `case::sqlite`; the SQLite run gets a fresh, migrated file in a temp directory. It replaced
  `on_both_backends!` and `#[sqlx::test]` in `db` too, so the whole server suite (about 1,440
  runs) passes on both. SQLite runs are fast: the `db` crate's 123 take under 2 s.
- **`schema_parity`** (`db/src/schema_parity.rs`) migrates both and compares tables, columns
  (name, nullability, storage), primary keys, foreign keys (with `ON DELETE`) and unique indexes.
  A second test checks that every Postgres time column has the fixed-width `GLOB` check on
  SQLite and every boolean the `IN (0, 1)` check. Known differences: the search tables,
  `change_device`, and the root-name index (`ifnull(parent_id, x'')` on SQLite).
- **Search** runs on FTS5. `db::PrefixQuery` replaces the `tsquery` string the `search` crate
  built: it holds the prefix terms and writes `'term':* & …` for Postgres or `"term"* …` for
  FTS5. SQLite ranks with `-bm25(search_fts, 10.0, 1.0)`, so name hits still come first.
  `search_entries` on SQLite has an `INTEGER PRIMARY KEY` that is the FTS rowid (a table
  without one may renumber rowids on `VACUUM`), and a trigger deletes the FTS row with it.
- **New bind types** in `params.rs`: `TextList` (`TEXT[]` on Postgres, a JSON array on
  SQLite; `sessions.auth_methods`, `login_codes.auth_methods`, `devices.client_requires`)
  and `JsonText` (`JSONB` on Postgres, JSON text on SQLite; WebAuthn state and credentials).
  Reads use `CAST(… AS TEXT)`, which both accept.
- **Rewritten as shared SQL**, no worse on Postgres: `UPDATE … FROM` and `DELETE … USING` as
  `EXISTS` / `IN` subqueries, `::BIGINT` as `CAST`, `strpos` as `NOT LIKE '%/%'`,
  `$1::uuid IS NULL` as `$1 IS NULL`, `now()` and intervals bound from Rust.
- **Postgres only, skipped on SQLite** (the single writer already serialises): `FOR UPDATE`,
  `FOR SHARE`, `pg_advisory_xact_lock`, `LOCK TABLE`, `SET CONSTRAINTS ALL IMMEDIATE`.
- **Steps instead of one statement on SQLite:** binning a subtree (Postgres uses a CTE that
  writes), recovery codes (`UNNEST` of `BYTEA[]`), the FTS upserts.
- **`edited_on` on new content** is written by the `UPDATE` itself
  (`CASE WHEN sha256 IS DISTINCT FROM … THEN <device>`), like the `INSERT`s in phase 1; the
  Postgres trigger stays and writes the same value.
- **`in_protected_folder()`** is the `in_protected_folder!` macro: the SQL function on Postgres,
  the same recursive CTE inline on SQLite.
- `database_info` reports `SQLite 3.x` on SQLite.

**Open for phase 4 and later:**

- **Name order.** `ORDER BY name` is byte order on SQLite and the database collation on
  Postgres. No test depends on mixed case; decide whether clients sort or SQLite gets a collation.
- **Protected-folder checks on SQLite** run the recursive CTE once per row in search, duplicates,
  shares and transfers. Fine at household scale; measure with a large tree before relying on it.
- The single-writer risk from phase 1 did not show up: no test waits on the writer while holding a
  transaction.
- `homespace-ctl` install choice, docs, the admin card's size, the SD card warning, and the web
  e2e suite against a SQLite server.

## Phase 4 findings

**Done.**

- **Install choice.** `homespace-ctl install` asks "PostgreSQL (recommended)" or "SQLite (small
  machines)" before the storage question. For SQLite the compose file has no `db` service, no
  `depends_on`, no database user or password (neither in `.env` nor in `secrets/`), and the app
  gets `DATABASE_URL: sqlite:///db/homespace.db` with the database directory (host folders) or a
  `db` volume mounted at `/db`. The image now has `/db` owned by the app user, so a fresh named
  volume is writable. `homespace-ctl` is also released for `linux-arm64`, so the installer runs
  on a Pi.
- **SD card warning.** The installer reads `/proc/self/mountinfo` for the mount that holds the
  database directory, or the engine's volume directory (`podman info` / `docker info`), and warns
  when it is an MMC device (major 179, or a `/dev/mmcblk*` source, which also catches btrfs and
  Raspberry Pi OS's `/dev/root`).
- **Admin card.** `DatabaseStatus` has `size_bytes` (`pg_database_size`, or
  `page_count * page_size` on SQLite; the WAL file is not counted), shown as "SQLite 3.54.0 ·
  120.0 MB · 1 migrations applied". New feature `database_size`; no client requires it.
- **Name order** is decided: SQLite registers a collation named `default` that compares
  case-folded names, lowercase first on ties. Every `ORDER BY` on a name or username writes
  `COLLATE "default"` (`name_order!`), which on Postgres is the database's own collation, so
  the SQL stays shared and Postgres behaves as before. Unicode letters fold, but accents still
  sort by code point, unlike `en_US.utf8`.
- **Clear error** when `HOMESPACE_DB_PASSWORD` is set with a SQLite URL
  (`DbError::PasswordForSqlite`) instead of "invalid value".
- **e2e on SQLite.** `E2E_DATABASE=sqlite` (`npm run test:web:sqlite`) gives each worker a SQLite
  file and skips the Postgres container; the CI web job runs both databases in a matrix. All 34
  web tests pass on SQLite, after `duplicates.spec.ts` was brought up to the tabbed duplicates
  page (it failed on Postgres too).
- **Docs.** README (SQLite section, `DATABASE_URL`, tests, install), e2e README, and the product
  site (a "SQLite for small machines" guide with its compose files).

**Left open:** the protected-folder CTE cost on a large tree (measure), `homespace-ctl db
convert` between backends (open question 3), and backups of a running SQLite server from inside
the image, which has no `sqlite3` (the docs stop the server for a copy).

## Open questions

Assumed for the spike: SQLite is a general "small server" option (1), and there are two
migration folders because the column types differ (2).

1. **Is SQLite still needed on the Pi?** Postgres 16 runs fine on a Pi 4 or 5 with 4 GB or more
   for one household. SQLite saves memory, a container and SD card writes, and it is the
   cheaper way to run tests. Which Pi is it, and should SQLite be built for the Pi alone or as a
   general "small server" option (the plan assumes the latter)?
2. **Two migration folders.** Every future schema change needs a Postgres and a SQLite file. Is
   that cost fine, or should new tables be written in a common SQL subset with one file for both
   where possible (the plan keeps two folders, simpler to reason about)?
3. **Moving between backends.** Needed in phase 1 (`homespace-ctl db convert`), or is "set up the
   Pi as a replica of the N100" (which works across backends) enough?
4. **Search quality.** Is FTS5 ranking that differs a little from Postgres acceptable on SQLite
   servers?
