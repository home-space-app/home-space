# SQLite next to Postgres

SQLite is an added database backend, chosen per server by `DATABASE_URL` (`sqlite://…`), for
small machines such as a Raspberry Pi. Every query in `server/crates/db` runs on both backends,
`homespace-ctl install` offers the choice, and the test suite and the web e2e suite run on both.
What is left is below. The second, connected story, primary and secondary instances that keep the
same data, is [replication.md](replication.md).

## Left

- **Protected-folder checks on a large tree.** On SQLite, `in_protected_folder!`
  (`server/crates/db/src/lib.rs`) inlines a recursive CTE that walks up from each row, where
  Postgres calls the `in_protected_folder()` SQL function. Search, duplicates, shares and
  transfers run it once per row. Fine at household scale; measure with a large tree before
  relying on it.
- **Backups of a running server.** The README says to copy `homespace.db` with its `-wal` and
  `-shm` files while the server is stopped, or to run `sqlite3 homespace.db ".backup copy.db"`
  while it runs. The image has no `sqlite3`, so a running container cannot be backed up from
  inside it.

## Open questions

- **Moving between backends.** Is `homespace-ctl db convert` needed, or is "set up a secondary
  on the other database and switch over" enough? A secondary on either backend already copies
  everything from a primary on the other one, and `homespace-ctl cluster switchover` makes it
  the primary (see [replication.md](replication.md)); the README says there is no conversion yet.
