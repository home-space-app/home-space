# SQLite next to Postgres

> **Status (2026-11-30):** plan only. It is the first of two connected stories; the second,
> primary and secondary instances that keep the same data, is [replication.md](replication.md).
> The open questions at the end need answers before phase 1.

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
| `UUID`, `TIMESTAMPTZ`, `BYTEA`, `BIGSERIAL` | Every table | `BLOB` (16 bytes) for UUIDs, `TEXT` RFC 3339 UTC for times, `BLOB`, `INTEGER PRIMARY KEY AUTOINCREMENT`. sqlx's `uuid` and `time` features encode both |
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
  Cargo.toml          # features "postgres" (default) and "sqlite"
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

## Open questions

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
