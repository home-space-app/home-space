# Disk health (SMART): what is left

> **Status (2026-12-12):** phases 1–4 are built, except e-mail. The host collector
> (`homespace-ctl disks`, `disks collect`, `disks setup` with a root systemd timer), the
> `disk-health` assessment crate with recorded smartctl fixtures, the server's ingest of the drop
> file, history, alerts (stale, missing disk, connection, reminders, acknowledgement), the
> `ServerAlertsChanged` event, the ntfy/JSON webhook with a test button, and the web client's
> Disks and Alerts cards with the admin banner. See README → Disk health.

## Notifications

- **E-mail.** `HOMESPACE_SMTP_URL` (`smtps://user@host:465`), `HOMESPACE_SMTP_PASSWORD_FILE`,
  `HOMESPACE_ALERT_EMAIL_FROM`, sent with `lettre` to every operator admin with an e-mail address
  (local accounts would need one; single sign-on accounts have it from the claims). Plugs in as a
  second channel next to the webhook in `monitoring::notify`, so the test button covers it.
  Also reusable for password reset links (`admin-panel.md`).
- **Desktop:** an OS notification through the tray when `ServerAlertsChanged` arrives and on
  start, for administrators. Today the event is ignored.
- **Android / iOS:** an in-app banner on start and while connected. Real push (FCM/APNs) stays
  out of scope; the webhook covers the phone.
- **`homespace-ctl status`:** one line per disk with its level (`server-manager.md` D6).

## Phase 5

- **Charts.** `GET /admin/disks/{id}/samples` exists; the web Disks card does not use it yet.
  Charts of reallocated/pending sectors or media errors, wear and temperature, and an endurance
  projection ("at the current rate, rated endurance is reached in about 14 months").
- **eMMC wear** (`/sys/block/mmcblk*/device/life_time`), for boards without SATA or NVMe.
- **Scheduled self-tests:** short weekly by default, long opt-in (`smartctl -t short|long`).
  Long tests on USB disks are often cut off by the bridge's sleep timer and wake the disk.
- **Pools:** degraded mdraid (`/proc/mdstat`), btrfs device error counters and ZFS pool state,
  failure signals SMART does not see. Maybe a separate feature.

## Open questions

1. **Hosts without systemd** (Alpine/OpenRC) need a cron line instead of `disks setup`'s units,
   and rootful Docker users may prefer a privileged sidecar container. Document or build?
2. **HTTP ingest** with a collector token, for a collector on another machine (a NAS, or a
   replication secondary reporting to the primary). Today each instance reads its own drop file.
3. **Sleeping disks.** Checks never wake a disk (`-n standby`). Should a disk asleep for 7 days
   be woken once a week for a check?
4. **Thresholds** are fixed in the `disk-health` crate. Configurable per server or per disk?
5. **Who is told.** Operator-tenant admins only, or also a separate `HOMESPACE_ALERT_EMAIL` for
   an operator with no account in the app?
6. **Existing tools.** Accept data from `smartd` or Prometheus `smartctl_exporter` instead of our
   collector?
7. **Endurance.** A TBW table per drive model, or are `percentage_used` (NVMe) and the ATA
   endurance indicator enough?
