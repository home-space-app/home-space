# Server manager (`homespace-ctl`)

`homespace-ctl` (`server/crates/ctl`) exists with `install`, `user add|list|admin|passwd|reset-2fa
[--tenant]`, `search reindex`, `secrets rotate` and `cluster ...`; `homespace` only serves. What
is left is everything after the first install: seeing how the server is doing, updating it,
changing settings, tenants, and taking over installs it did not make.

## Problem

After `homespace-ctl install` the operator has a `compose.yaml`, a `.env` (and `secrets/`) in the
installation directory (`/opt/homespace` by default), but no way to see how the server is doing
without `docker stats` and `du`, no way to know a new release is out other than watching GitHub,
and no way to change a setting other than editing `.env` by hand. Multi-tenancy
(`multi-tenancy.md`) is built in the server (tenant ids, per-tenant `_n` settings,
`HOMESPACE_TENANT_MODE=host`), but its `tenant ...` administration commands are not. Servers set up
by hand (README "Running on a server by hand", "Compose") are not managed at all.

## Goal

`homespace-ctl`, with plain subcommands for people and scripts alike, also:

1. **Shows how the running server is doing**: CPU and memory of each container (from
   `docker stats` / `podman stats`), health, uptime, file storage size, database size and free
   disk space.
2. **Shows when an update is available and installs it** with compose (`pull` + `up -d`).
3. **Changes settings later** and **manages tenants**.
4. **Adopts installs** made with one of the documented methods.

Not in scope for the first version: Kubernetes or bare-metal (non-container) installs, Windows
and macOS hosts for the compose commands (Linux only; Docker Desktop may work but is not tested),
reverse proxy and TLS setup beyond the nginx example `install` writes, backups beyond a database
dump before an update, Postgres major-version upgrades.

The tool never talks to the Docker or Podman API directly: it shells out to the compose CLI
(`Installation::compose` in `server/crates/ctl/src/installation.rs`), so every action can be
reproduced by hand. `~/.config/home-space/installation.toml` (or `HOMESPACE_CTL_CONFIG`) records
the installation directory and engine; without `DATABASE_URL`, database commands run as
`<engine> compose exec app homespace-ctl ...`.

## Design choices

### D1. Version mismatch

`homespace-ctl` never migrates: the server applies migrations when it starts. Run on the host with
`DATABASE_URL`, a ctl older or newer than the schema may fail on a query. Still to do: check the
server version first (from `/capabilities` or `_sqlx_migrations`) and refuse on a mismatch.

Going through the admin HTTP API is still a candidate for commands that don't need the database
directly (storage stats, reindex) once endpoints exist.

### D2. Crate layout

- `server/crates/config`: `Config`, `TenantSettings`, `checks` and the tenant secret loading,
  moved out of `app` (today `server/crates/app/src/config.rs`, `config/` and `tenants.rs`) so
  `ctl` validates settings exactly as the server does (secret strength, https-or-loopback URLs,
  OIDC completeness) before writing them.
- `server/crates/admin`: the commands in `ctl/src/commands/{user,search}.rs`, plus `tenant` and
  `stats`, as library functions returning data (not printing), so text and `--json` output
  share them.

### D3. Finding the container engine and compose

`install` probes `docker compose version` and `podman compose version` and whether the engine is
rootless (`install/runtime.rs`), and stops when neither works. Still to do:

- Standalone `docker-compose` (v2; v1 refused: too old for `depends_on` conditions and
  `--format json`) and `podman-compose` (1.1 or newer for `--format json` on `ps`).
- Engine checks: daemon running, user in the `docker` group, cgroup v2 for stats.
- When nothing is found, show the install command for the detected distribution
  (`/etc/os-release`); it never installs packages itself.
- Save the compose command and rootless flag in `installation.toml` so later runs don't probe
  again; `homespace-ctl doctor` re-probes.

### D4. Compose file

The compose file is rendered by `install/render.rs` (pinned `homespaceapp/home-space:<version>`
image, no published database port, secret files or env-file mode). Still to do:

- Per-tenant variables: tenant *n*'s variables are `HOMESPACE_JWT_SECRET_2`,
  `HOMESPACE_OIDC_ISSUER_2` and so on, and the fixed `environment:` list can't pass names that
  aren't known in advance; use `env_file: .env` on `app` instead.
- A `healthcheck` on `app` that calls `/api/v1/health` (needs a probe, since the chainguard image
  has no curl). Today only `db` has one.
- The user may edit the generated file. The tool keeps a hash of what it wrote and, when the
  file was changed, shows a diff and asks before overwriting it on update.

### D5. Configuration: a settings schema

`homespace-ctl config` and a non-interactive `install --answers answers.toml` are generated from
one table in `ctl` (name, description, kind, default, required, per-tenant or global), kept in sync
with `Config` by a test that compares it with the clap definitions, so a new server setting can't
be forgotten.

Kinds: secret (generated, masked, never shown again unless asked), URL, bool, integer with unit
(bytes shown as `10 GiB`), path, choice. Everything is validated with the `config` crate (D2)
before it is written.

Not asked by `install` yet: the provider group required for single sign-on, the limits (max
upload size, transfer TTL, user deletion delay; pre-filled, can be skipped), and checking the OIDC
issuer by fetching its discovery document.

The secrets mode (secret files or env file) is chosen in `install`; switching it later is a
`homespace-ctl config` change.

**Multi-tenancy.** `homespace-ctl config` shows tenant 1 with the unsuffixed names (as the server
reads them) and `--tenant <n>` the `_n` names. `tenant add` creates the row and domain, then
generates that tenant's JWT secret and secrets key, writes `HOMESPACE_JWT_SECRET_<n>` (or
`secrets/jwt_secret_<n>` and `HOMESPACE_JWT_SECRET_<n>_FILE`, adding the secret to the compose
file) and the other settings, switches `HOMESPACE_TENANT_MODE` to `host` when a second tenant
appears (after asking), and offers the restart the server needs (the multi-tenancy plan: tenant
changes need a restart). The `ensure_distinct_secrets` check runs before writing.

**Changing a setting later** writes the file and offers `compose up -d` (which recreates only
`app`). Settings that are dangerous to change are marked and need confirmation: the public URL
or a domain (WebAuthn RP id of protected folders, OIDC callbacks, saved client URLs) and the
database password (Postgres keeps the old one, the tool runs `ALTER USER` through
`compose exec db psql` first). The JWT secret and secrets key change only through
`homespace-ctl secrets rotate`.

### D6. Status

`homespace-ctl status` prints a snapshot (`--watch` refreshes it every 2 seconds, `--json` for
monitoring scripts).

- **Containers**: from `compose ps --format json`: state, health, uptime, restart count, image
  tag. From `docker stats --no-stream --format '{{json .}}'` /
  `podman stats --no-stream --format json` (field names differ, normalised into one struct):
  CPU %, memory used / limit, network and block I/O.
- **Storage**: `homespace-ctl stats storage --json` (through the admin API when run away from
  the server) reports bytes of live files, versions and the recycle bin (the same numbers as the
  admin panel's Server status), unfinished uploads, the top users by usage, free space of the
  `/data` filesystem, and the database size. With `--watch` refreshed every minute, since it
  queries the database.
- **Version**: running version, latest release, and an "update available" badge (D7).
- **Logs**: `homespace-ctl logs [-f] [--level warn]` wraps `compose logs --tail 200 app`.
- `start`, `stop` and `restart` wrap the compose commands.

Rootless Podman without cgroup v2 delegation can't report CPU; `status` says so instead of
showing zeros.

### D7. Update check and update

**Check.** The latest release comes from the GitHub releases API
(`/repos/home-space-app/home-space/releases/latest`, which skips pre-releases), cached for 6
hours in the install directory. The running version comes from the `version` field of
`GET /api/v1/capabilities` (fallback: the image's `org.opencontainers.image.version` label via
`docker image inspect`). `update` shows the release notes. The check runs only when the tool runs;
there is no background service. It can be turned off (`update_check = false` in
`installation.toml`) and sends nothing but the HTTP request (generic User-Agent, no install id).

**Update** (`homespace-ctl update [--to <version>]`). The image is pinned to the version of the
`homespace-ctl` that installed it; moving to another version comes only with `update`.

1. Refuse if the target is older than the running version (downgrades go through `rollback`).
2. Show the release notes and warn about notes marked breaking.
3. Dump the database: `compose exec db pg_dump -Fc` into `backups/homespace-<version>-<date>.dump`
   (on by default, can be skipped). Migrations are forward-only, so this is the way back.
4. Write the new image tag into the compose file, keeping the previous one in
   `installation.toml`.
5. If the new release's compose file differs from the installed one, show the diff (D4).
6. `compose pull app`, then `compose up -d`; the server applies migrations on start.
7. Wait for the app to be healthy (timeout 2 minutes). On failure show the last log lines and
   offer `rollback`: restore the previous version and, if migrations ran, restore the dump.

The database image is pinned (`postgres:18`) and never changed by `update`; a Postgres major
upgrade is a separate, documented procedure.

**Updating the tool itself** is needed before a server update whose compose file changed. Plan:
`homespace-ctl self-update` downloads the matching release binary, checks it against the
`SHA256SUMS` file of the release, and replaces itself; when installed from a package (.deb/.rpm)
it tells the user to use the package manager instead.

### D8. Remaining command changes

- `homespace-ctl tenant ...` (planned in `multi-tenancy.md`).
- Every command gets `--json` output for scripts.

### D9. CLI stack

- Prompts (setup questions, confirmations) only when standard input is a terminal; otherwise
  every answer must come from flags or `--answers`, so scripts never hang.
- `serde_json` for compose/stats output, `reqwest` (rustls) for the release check and the OIDC
  discovery probe.
- Compose commands are run through one type that builds the argument list, so it is
  unit-testable with recorded outputs of Docker, Podman and podman-compose.

### D10. Distribution

Optional later: an install script (`curl ... | sh` that only downloads and checks the binary),
`.deb`/`.rpm` like the desktop client.

### D11. Existing installs

`homespace-ctl adopt [<dir>]` (`install` can point to it when it finds one) takes over an install
only when it matches one of the documented methods; anything else is reported as "not managed"
and left untouched, and the tool's other commands refuse to touch it.

Recognised:
- the README "Running on a server by hand" setup: a checkout with `compose.yaml` +
  `compose.prod.yaml` and a `.env` next to them;
- the README "Compose" setup: `compose.yaml` alone, named volumes `pgdata` and `files`.

Detection: the compose project's containers (`com.docker.compose.project` labels, `compose ls`)
and their config files, compared with the known files of released versions by hash; local
edits are shown as a diff and the user decides whether to keep or drop them.

Adopting: stop the stack, write the image-based compose file (D4) keeping the same volumes or
bind directories and the same project name, so no data moves; carry the `.env` over in env-file
mode (switching to secret files is offered afterwards); remove the Postgres port mapping; pin the
image to the version that was running; record it in `installation.toml`; start and wait for
healthy. The original files are kept as `*.pre-ctl` for going back. Installs that run as root
with a `homespace` system user (`compose.prod.yaml`) are adopted as they are.

## Phases

1. **Split, finished**: `config` and `admin` crates (D2), `--json` output, version check (D1).
2. **Settings**: compose detection beyond the plugins (D3), compose file changes (D4), settings
   schema, `config` and `install --answers answers.toml` (D5).
3. **Status**: stats, storage, logs (D6), `status --json`.
4. **Updates**: check, update with dump, rollback, self-update (D7).
5. **Tenants**: the `tenant ...` commands and per-tenant settings (D5); the server side exists.
6. **Adopt** (D11).

Testing: unit tests for parsing compose/stats output (recorded fixtures for Docker 27+,
Podman 5, podman-compose 1.x), the settings schema test (D5), and an integration test in CI
that runs `install --answers` against Docker, checks the server comes up, then `update --to` the
same version.

## Open questions

1. **Adopted root installs (D11)**: adopt the README's rootful production setup as it is (the
   plan), or require moving it to rootless first?
2. **Update channel**: only stable releases, or an opt-in for pre-releases?
3. **Automatic updates**: out of scope, or a systemd timer that runs `update --yes` (with the
   dump) at night?
4. **Rollback**: is restoring the pre-update dump acceptable when migrations ran, given writes
   made after the update are lost?
5. **Remote management**: should the tool manage a server over SSH from a laptop
   (`--host ssh://server`, using `DOCKER_HOST`/`CONTAINER_HOST`), or always run on the server?
6. **systemd**: for rootless Podman, generate a Quadlet / `systemctl --user` unit so the server
   starts at boot (compose `restart: unless-stopped` doesn't survive a reboot there without
   `podman-restart.service`)?
