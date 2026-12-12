# Disk health (SMART)

> **Status (2026-12-02):** plan only.

## Problem

A home server usually runs on one or two disks, often a single USB disk on a Raspberry Pi or a
consumer SSD in a mini PC. When that disk dies, the files are gone unless a backup exists
(`server-backup.md`) and the database is gone unless it lives elsewhere. Disks rarely die
without warning: reallocated and pending sectors, uncorrectable read errors, NVMe spare blocks
and wear usually show up weeks or months before. Today nobody looks. The admin panel shows free
space, but nothing about whether the disk is healthy.

## Goal

- The server knows the SMART health of the disks that hold its blobs and its database (and,
  optionally, every other disk on the host).
- It tells the administrators, without them opening anything, when a disk is degrading and
  should be replaced, in plain words: "The data disk (WD Red 4 TB) has 24 reallocated sectors,
  up from 8 last week. Plan to replace it and check that your backup is current."
- It keeps a short history, so a slowly growing problem is visible and an SSD's wear can be
  projected ("at the current rate, rated endurance is reached in about 14 months").
- It works with the default install: rootless Podman or Docker, server image running as uid
  65532, on x86 mini PCs and on a Pi with USB enclosures.
- Silence must never mean "healthy": if health data stops arriving, that is itself a warning.

Non-goals: replacing `smartd` for people who already run it, RAID/pool management, predicting
failure with machine learning, SD cards (they have no SMART).

## Overview

```
 host (root, systemd timer, every 6 h)                     container (uid 65532, no devices)
 ┌───────────────────────────────────────────┐             ┌──────────────────────────────────┐
 │ homespace-ctl disks collect               │             │ homespace (server)               │
 │  1. smartctl --scan-open --json           │  disks.json │  disk-health ingest job          │
 │  2. smartctl --json -x -n standby <dev>   │ ──────────▶ │   parse + assess (disk-health)   │
 │  3. map data/db dirs to physical disks    │  bind mount │   disks, disk_samples, alerts    │
 │  4. write /var/lib/homespace/health/      │  read-only  │   Hub → admins, webhook/email    │
 └───────────────────────────────────────────┘             └──────────────────────────────────┘
```

The privileged part (talking to the disks) runs on the host, as small and locked down as
possible. Everything else (deciding what is wrong, history, alerts, UI) runs in the server,
so rules improve with server updates and the server needs no new privileges.

## Design choices

### D1. Reading SMART needs privileges the server must not have

- SATA/USB disks are read with ATA pass-through (`SG_IO`), which needs `CAP_SYS_RAWIO` and
  write access to `/dev/sdX`. NVMe SMART is an admin command (`NVME_IOCTL_ADMIN_CMD`), which
  needs `CAP_SYS_ADMIN`.
- Rootless Podman cannot hand real block devices with those capabilities to a container at all,
  and in rootful Docker it means `--privileged` or `cap_add` plus `devices:` on the server, the
  process that faces the internet. Both are out.

**Proposal:** a separate **collector** on the host, run as root by a systemd timer, that only
reads SMART and writes a file. Options considered:

| Option | Works rootless | Privileges | Notes |
|---|---|---|---|
| **Host collector (systemd timer)** (proposed) | yes | root, but `PrivateNetwork`, `ProtectSystem=strict`, capability set limited to `CAP_SYS_RAWIO CAP_SYS_ADMIN` | needs `smartmontools` on the host and a one-time `sudo` |
| Privileged sidecar container (`compose --profile smart`) | no | `cap_add: [SYS_RAWIO, SYS_ADMIN]`, `devices:` listed by hand | only rootful Docker; devices change names when USB disks are replugged |
| SMART in the server process | no | server becomes privileged | rejected |
| Read an existing `smartd` / `smartctl_exporter` | yes | none new | optional input later for people who already run them (open question 9) |

The collector is a subcommand of the tool the operator already has, `homespace-ctl disks
collect` (`server-manager.md` D1: a static musl binary on the host). It is the only piece that
needs root. `homespace-ctl disks setup` writes the unit files and asks for `sudo` once:

```ini
# /etc/systemd/system/homespace-disks.service
[Service]
Type=oneshot
ExecStart=/usr/local/bin/homespace-ctl disks collect --out /var/lib/homespace/health \
          --data-dir /srv/homespace/files --db-dir /srv/homespace/db
CapabilityBoundingSet=CAP_SYS_RAWIO CAP_SYS_ADMIN CAP_DAC_OVERRIDE CAP_CHOWN
NoNewPrivileges=yes
PrivateNetwork=yes
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=/var/lib/homespace/health
# /etc/systemd/system/homespace-disks.timer: OnBootSec=5min, OnUnitActiveSec=6h, RandomizedDelaySec=10min
```

Without the collector the admin panel says "Disk health is not set up" with the one command to
run, instead of showing nothing.

### D2. `smartctl --json`, not a native ioctl implementation

**Proposal:** the collector runs `smartctl` (smartmontools ≥ 7.0, JSON output format 1) and
passes its JSON on unchanged. The server parses the fields it needs.

- **USB enclosures** are the hard case and the common one on a Pi. Each bridge chip needs its
  own pass-through: SAT for most SATA bridges, `sntjmicron`, `sntasmedia` and `sntrealtek` for
  USB-to-NVMe bridges, plus a database of quirky bridges that must not be sent ATA commands.
  smartmontools has years of these quirks; re-implementing them is most of the work and most of
  the bugs.
- **Attribute meaning is vendor-specific** for ATA (attribute 177 is wear on Samsung, something
  else elsewhere). smartctl's `drivedb.h` names them per model; its JSON carries the name.
- **NVMe** would be easy natively (one log page, fixed layout), but it is the minority on the
  hardware we target, and having two code paths doubles the testing.
- Packaging: `smartmontools` is in every distribution (Raspberry Pi OS bookworm ships 7.3).
  `disks setup` checks `smartctl --version` and prints the install command when missing.

A native NVMe reader (no `smartctl` needed) can be added later behind the same raw-JSON
boundary if smartmontools turns out to be a hurdle.

Rules for running it:

- `smartctl --scan-open --json` finds devices and their `-d` type; the collector then runs
  `smartctl --json=c -x -n standby,0 -d <type> <dev>` for each.
- `-n standby` never wakes a sleeping HDD (USB HDDs on a Pi spin down a lot). A skipped disk
  keeps its previous state, marked "asleep at the last check".
- A disk whose bridge refuses SMART is reported as **health unknown** with smartctl's
  message, not left out, so the admin knows that disk is unmonitored.
- Exit status bits from smartctl are kept: bit 3 ("disk failing") and bit 4/5 (prefail/
  usage attributes past threshold) are signals in their own right.

### D3. Which disks, and what they hold

Device names (`/dev/sda`) change when USB disks are replugged, so a disk's **identity** is its
WWN when present, otherwise `model + serial`. The collector also maps the install's data and
database directories (`HOMESPACE_DATA_DIR` and `HOMESPACE_DB_DIR` in the `.env` of the
installation that `~/.config/home-space/installation.toml` records, or `--data-dir/--db-dir`)
to the physical disks behind them, through `findmnt` and `lsblk -s` (so LVM, LUKS, mdraid and
multi-device btrfs resolve to all their member disks). Each disk gets roles: `data`, `database`, `system`, or none.

By default every disk smartctl finds is reported; alerts for disks with no role are lower
priority (open question 6).

eMMC (Pi CM4, some mini PCs) has no SMART but exposes wear in sysfs
(`/sys/block/mmcblk0/device/life_time` and `pre_eol_info`, readable without root). The
collector includes it as kind `emmc` (phase 5). SD cards have nothing useful and are reported
as "not monitorable".

### D4. The drop directory

The collector writes `/var/lib/homespace/health/disks.json` (write to a temp file, `fsync`,
rename) with mode 0644: it holds no secrets, only disk models and serials, and under rootless
Podman the server's uid is a subuid on the host, so world-readable is simplest. The compose file written by
`homespace-ctl install` (`server/crates/ctl/src/install/render.rs`) bind-mounts the directory read-only at
`/run/homespace/health`. The server polls the file's mtime every minute.

```json
{
  "format": 1,
  "collected_at": "2026-12-02T12:00:00Z",
  "host": "pi",
  "collector_version": "0.9.0",
  "smartctl_version": "7.3",
  "disks": [
    {
      "identity": "wwn:5000c500a1b2c3d4",
      "device": "/dev/sda",
      "roles": ["data"],
      "status": "ok",            // ok | standby | unsupported | error
      "message": null,
      "smartctl_exit": 0,
      "smartctl": { /* unchanged smartctl --json -x output */ }
    }
  ]
}
```

**Why a file and not an HTTP endpoint:** no new route reachable through the reverse proxy, no
token to generate, store and rotate, the collector keeps `PrivateNetwork=yes`, and an operator
can run `collect` by hand and see exactly what the server gets. An authenticated
`POST /operator/disk-report` remains possible later for a collector on another machine (a
NAS mounted over NFS, a replication secondary); see open question 2.

### D5. Assessment: a pure crate with fixtures

A new crate `server/crates/disk-health` takes the parsed smartctl JSON plus the disk's history
and returns `Assessment { health: Ok | Watch | Replace | Failing | Unknown, findings: Vec<Finding> }`.
It does no I/O, so it is unit-tested against a folder of real smartctl JSON files, including
failing drives (smartmontools' issue tracker and the Backblaze data set have plenty), USB
bridges and NVMe drives with a set `critical_warning`. `homespace-ctl disks` uses the same
crate to print an assessment on the host, which is useful on its own before any server work.

Levels, from the admin's point of view:

| Level | Meaning | Tells the admin |
|---|---|---|
| Ok | nothing found | — |
| Watch | an early sign; many disks live for years like this | keep an eye on it, check the backup |
| Replace | the disk is degrading | plan a replacement in the coming weeks |
| Failing | the disk says it is failing, or errors grow fast | back up now and replace |
| Unknown | no SMART, unsupported bridge, or stale data | set it up / check the collector |

**ATA (SATA, SATA behind USB).** Use raw values for counters, because normalized values hide
early growth.

| Signal | Watch | Replace | Failing |
|---|---|---|---|
| `smart_status.passed == false` (drive's own verdict) | | | ✔ |
| any attribute with `when_failed: "now"` (normalized ≤ threshold) | | | ✔ |
| any prefail attribute with `when_failed: "past"` | ✔ | | |
| 5 Reallocated_Sector_Ct | > 0 | ≥ 100, or grew in the last 30 days | grew by ≥ 50 in 7 days |
| 197 Current_Pending_Sector | > 0 | still > 0 after 7 days, or grows | ≥ 100 |
| 198 Offline_Uncorrectable | | > 0 | grows |
| 187 Reported_Uncorrect | > 0 | grows | |
| 10 Spin_Retry_Count (HDD) | > 0 | grows | |
| 5/196 on SSDs, plus 181/182 program/erase fail | > 0 | grows | |
| SSD wear: ATA Device Statistics "Percentage Used Endurance Indicator", else vendor attribute (177, 231, 233, 202) | ≥ 80 % | ≥ 95 % | |
| last self-test in the log failed | | | ✔ |
| ATA error log count grows | ✔ | | |

The thresholds follow the attributes Backblaze found most predictive (5, 187, 188, 197, 198),
which they report are non-zero on most failed drives and few healthy ones. 188 Command_Timeout
is kept as history only: its raw value is packed differently per vendor and noisy over USB.

**Connection, not the disk.** 199 UDMA_CRC_Error_Count growing means a bad cable, enclosure or
USB bridge. It produces a separate "connection problem" finding ("check the cable or try another
enclosure"), never "replace the disk". This matters for Pi users.

**NVMe.**

| Signal | Watch | Replace | Failing |
|---|---|---|---|
| `critical_warning` bit 0 (spare below threshold) | | | ✔ |
| bit 2 (reliability degraded) or bit 3 (read-only) | | | ✔ |
| bit 1 (temperature) | ✔ | | |
| bit 4 (volatile memory backup failed) | ✔ | | |
| `available_spare` | ≤ 2 × threshold | ≤ threshold | |
| `percentage_used` | ≥ 80 % | ≥ 100 % | |
| `media_errors` | > 0 | grows | grows by ≥ 10 in 7 days |

`num_err_log_entries` is history only: many drives log harmless entries. `unsafe_shutdowns`
growing is an informational finding ("power loss or a USB disconnect"), useful for Pis with weak
power supplies.

**SCSI/SAS** (rare at home): health status, grown defect list (like reallocated sectors) and
uncorrected error counters, with the same levels.

**Temperature** for every kind: a finding above the drive's own limit when it reports one
(NVMe `wctemp`, ATA SCT temperature limits), else 55 °C for HDDs and 70 °C for SSDs, only
after two reports in a row.

All thresholds are constants with a name in the crate. Making them configurable is open
question 7.

### D6. History and trends

```sql
CREATE TABLE disks (
    id             UUID PRIMARY KEY,
    identity       TEXT NOT NULL UNIQUE,     -- wwn:… or model+serial
    host           TEXT NOT NULL,
    kind           TEXT NOT NULL,            -- ata_hdd | ata_ssd | nvme | scsi | emmc
    model          TEXT, serial TEXT, firmware TEXT,
    capacity_bytes BIGINT,
    roles          TEXT NOT NULL,            -- comma-separated: data,database,system
    device         TEXT,                     -- last seen /dev path, display only
    health         TEXT NOT NULL,            -- ok | watch | replace | failing | unknown
    findings       TEXT NOT NULL,            -- JSON array of findings
    last_report    TEXT,                     -- JSON: raw smartctl output, latest only
    first_seen     TIMESTAMPTZ NOT NULL,
    last_seen      TIMESTAMPTZ NOT NULL,
    retired_at     TIMESTAMPTZ               -- admin marked it as removed
);

CREATE TABLE disk_samples (
    disk_id     UUID NOT NULL REFERENCES disks (id) ON DELETE CASCADE,
    taken_at    TIMESTAMPTZ NOT NULL,
    power_on_hours BIGINT, temperature_c INTEGER,
    reallocated BIGINT, pending BIGINT, offline_uncorrectable BIGINT,
    reported_uncorrect BIGINT, crc_errors BIGINT, spin_retry BIGINT,
    media_errors BIGINT, error_log_entries BIGINT, unsafe_shutdowns BIGINT,
    percentage_used INTEGER, available_spare INTEGER, bytes_written BIGINT,
    PRIMARY KEY (disk_id, taken_at)
);
```

- Server-wide tables with no `tenant_id`: disks belong to the host, not to a tenant
  (`multi-tenancy.md`, Administration). Written as portable SQL for both migration sets
  (`server/migrations/postgres`, `server/migrations/sqlite`, see `sqlite.md`); JSON stored as `TEXT`.
- Every report adds one sample per disk (4 a day). Samples older than 90 days are thinned to
  one a day by the existing daily `prune` job in `server/crates/app/src/jobs.rs`; daily samples are kept for
  3 years. That is roughly 1,500 rows per disk.
- Trend rules ("grew in the last 30 days") read the samples. Projection: a least-squares line
  through `percentage_used` (or the ATA endurance value) over the last 90 days gives "rated
  endurance reached around <month year>", shown only with at least 30 days of data and a
  positive slope. Same for `bytes_written` against the drive's TBW when the model is known
  (open question 10).

### D7. Alerts

Findings become **alerts** in their own table, so they survive restarts and can be
acknowledged:

```sql
CREATE TABLE server_alerts (
    id               UUID PRIMARY KEY,
    kind             TEXT NOT NULL,   -- disk_health | disk_missing | health_stale | disk_connection
    subject          TEXT NOT NULL,   -- disk id, or 'collector'
    level            TEXT NOT NULL,   -- watch | replace | failing
    message          TEXT NOT NULL,
    first_seen       TIMESTAMPTZ NOT NULL,
    last_seen        TIMESTAMPTZ NOT NULL,
    last_notified    TIMESTAMPTZ,
    acknowledged_by  UUID REFERENCES users (id) ON DELETE SET NULL,
    acknowledged_at  TIMESTAMPTZ,
    resolved_at      TIMESTAMPTZ
);
```

The table is generic on purpose: backup failures (`server-backup.md`), replication lag
(`replication.md`) and a full disk can raise alerts through the same path later.

When to notify, so it is useful and not noise:

- **Gets worse**: a new alert, a higher level, or a counter that grew again (reallocated 8 → 24)
  notifies at once.
- **Stays bad**: a reminder every 7 days for Replace and every day for Failing, until
  acknowledged. Acknowledging silences reminders until the level rises again.
- **Gets better**: pending sectors back to 0 resolves that alert and sends one "recovered"
  notice. Reallocated sectors never go down, so that alert only resolves when the disk is
  retired.
- **Stale data**: no report for 2 × the interval + 1 hour (13 h by default) raises
  `health_stale` ("Disk health hasn't been checked since …; the collector may have stopped").
  Also raised once when the feature has never received a report but the install says it was set
  up.
- **Disk missing**: a disk with a role that is absent from a report raises `disk_missing`
  (a USB disk dropped off the bus). A disk with no role that disappears is marked gone quietly.
- **Retire**: when a disk was replaced, the admin marks the old one as retired, which resolves
  its alerts and hides it.

### D8. How alerts reach the administrators

Who: administrators of tenant 1 (the operator's tenant), following the rule already set in
`multi-tenancy.md` that server-wide facts are shown only there. In a single-tenant install that
is every admin.

There is no email and no mobile push in the server today, and the existing websocket only
reaches open clients. An admin who never opens the app would never see a warning, so an
out-of-band channel is part of the feature, not an extra.

1. **In the apps (phase 3).** `GET /admin/alerts` and `POST /admin/alerts/{id}/acknowledgement`.
   A new `Event::ServerAlertsChanged` goes over the existing `Hub` to the admins' sockets.
   - Web: a banner at the top of every page for admins while an unacknowledged Replace or
     Failing alert exists, linking to Administration → Disks.
   - Desktop (iced): an OS notification through the tray when the event arrives, and on start.
   - Android / iOS: an in-app banner on start and while connected. Real push (FCM/APNs) needs a
     relay service and is out of scope; the out-of-band channels cover the phone.
2. **Out of band (phase 4)**, configured by the operator with environment variables (secrets
   through `_FILE`, as elsewhere):
   - **Webhook**: `HOMESPACE_ALERT_WEBHOOK_URL`, a JSON POST. With
     `HOMESPACE_ALERT_WEBHOOK_FORMAT=ntfy` it sends ntfy's format (title, priority, tags), which
     gives free phone push through the ntfy app or a self-hosted ntfy server; Gotify and
     Home Assistant accept a plain JSON webhook. Smallest change with the biggest reach.
   - **Email**: `HOMESPACE_SMTP_URL` (`smtps://user@host:465`), `HOMESPACE_SMTP_PASSWORD_FILE`,
     `HOMESPACE_ALERT_EMAIL_FROM`, sent with `lettre` to every operator admin who has an email
     address (local accounts would need one; OIDC accounts have it from the claims). Also
     reusable for password reset links (`admin-panel.md`).
   - A "Send test notification" button in the admin panel for both.
3. **Logs.** Every new alert is logged at `warn` (`error` for Failing), so `homespace-ctl logs`
   and existing log monitoring see it.
4. **`homespace-ctl status`** shows one line per disk with its level (`server-manager.md` D6).

### D9. API and protocol

| Method | Path | Purpose |
|---|---|---|
| GET | `/admin/disks` | disks with health, findings, roles, last seen, collector status |
| GET | `/admin/disks/{id}/samples?since=` | history for charts |
| PATCH | `/admin/disks/{id}` | `{ "retired": true }` |
| GET | `/admin/alerts` | open alerts |
| POST | `/admin/alerts/{id}/acknowledgement` | acknowledge |
| POST | `/admin/alerts/test` | send a test notification through every configured channel |

All behind `AdminUser`, and 404 for admins of tenants other than 1. New features in
`shared/protocol/src/features.rs`: `DISK_HEALTH` ("Disk health on the administration page") and
`SERVER_ALERTS` ("Server alerts for administrators"). No client `REQUIRES` them: clients hide
the section and banner on older servers. `ServerStatus` gains an optional `disk_health` summary
(worst level, collector last seen), which older clients ignore.

### D10. UI

Administration → Server status gets a **Disks** section: one card per disk with model, size,
roles, level badge, power-on time, temperature, and the findings in plain sentences. Opening a
card shows charts (reallocated/pending or media errors, wear, temperature) from the samples and
the raw smartctl output for people who want it. A disk with no data shows why (asleep,
unsupported bridge, not set up).

## Phases

1. **Assessment crate and local command.** `disk-health` crate with the ATA/NVMe/SCSI parsers,
   rules and fixture tests; `homespace-ctl disks` runs smartctl and prints the assessment (with
   `sudo`). Useful immediately, no server change.
2. **Collector and ingest.** `disks collect`, `disks setup` (systemd units), the drop directory
   in the compose template, the server's ingest job, `disks`/`disk_samples` tables, `GET
   /admin/disks`, the web Disks section.
3. **Alerts in the apps.** `server_alerts`, notification rules (D7), `ServerAlertsChanged`, web
   banner, desktop notification, mobile in-app banner, stale and missing-disk alerts.
4. **Out-of-band notifications.** Webhook (ntfy format) and SMTP email, test button.
5. **More.** Trend charts and endurance projection, eMMC wear, scheduled self-tests, optional
   RAID/btrfs/ZFS state.

## Open questions

1. **Root on the host.** Is a root systemd timer (locked down, D1) acceptable as the default,
   with a privileged sidecar documented for rootful Docker users who prefer containers? Hosts
   without systemd (Alpine/OpenRC) would need a cron line instead.
2. **File drop or HTTP.** The plan uses a read-only bind-mounted file (D4). An HTTP endpoint
   with a collector token is needed only for a collector on another machine; is that wanted now
   (for example the replication secondary in `replication.md`, or a NAS)?
3. **Out-of-band channel first.** Webhook/ntfy first (small, gives phone push), then email? Or
   email first because it needs no extra app?
4. **Self-tests.** Should the collector start a short self-test weekly and a long one monthly
   (`smartctl -t short|long`)? Long tests on USB HDDs are often cut off by the bridge's sleep
   timer, and they wake the disk. Proposal: short weekly on by default, long opt-in.
5. **Interval.** Every 6 hours with `-n standby` (never wake a sleeping disk). Is that right for
   disks that are almost always asleep, or should a disk that has been asleep for 7 days be
   woken once a week for a check?
6. **Which disks.** Report every disk on the host, or only those holding the data and the
   database? Proposal: all, with lower priority (Watch never notifies out of band) for disks
   with no role.
7. **Thresholds.** Fixed, well-documented defaults, or configurable per server (env vars) or per
   disk (admin panel)?
8. **Who is told.** Operator-tenant admins only, or also a separate `HOMESPACE_ALERT_EMAIL`
   for an operator who has no account in the app?
9. **Existing tools.** Should the server also accept data from an existing `smartd` or
   Prometheus `smartctl_exporter`, for people who already run them, instead of our collector?
10. **Endurance.** Is a TBW table per drive model worth maintaining, or is `percentage_used`
    (NVMe) and the ATA endurance indicator enough?
11. **Pools.** Should degraded mdraid (`/proc/mdstat`), btrfs device error counters and ZFS pool
    state be part of this feature (they are failure signals SMART does not see), or a separate one?
