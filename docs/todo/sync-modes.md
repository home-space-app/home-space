# Sync direction per folder on the desktop

> **Status (2026-11-29):** plan only. It came out of the backup discussion
> ([server-backup.md](server-backup.md)): instead of a separate desktop backup, each synced folder
> gets a direction, and **Upload only** gives the desktop what auto-upload gives the phones.

## Problem

Every desktop mapping is two-way today (`clients/sync-core`). That is the most useful mode, but
not always the wanted one:

- A camera import folder, `Downloads` or a screenshots folder should go up to the server and stay
  there even after the local copy is cleaned up. On a phone that is auto-upload
  (`clients/mobile-core/src/autoupload`, `docs/specs/mobile-sync.feature`); the desktop has no
  way to do it.
- A folder the user only reads on this computer (a shared "Scans" folder filled from the web or
  the phone) should come down, and a local slip should never change the server.

## The three modes

| Mode | Label | Local changes | Server changes |
|---|---|---|---|
| `two_way` | **Two-way** (default, today's behaviour) | Go up | Come down |
| `upload` | **Upload only** (computer → server) | New and changed files go up. Local deletes, moves and renames **stay local** | Never applied locally |
| `download` | **Download only** (server → computer) | Never sent | Come down, including moves, renames and deletes |

### Upload only = desktop auto-upload

It follows the mobile auto-upload rules on purpose, so the two behave the same and the
`mobile-sync.feature` scenarios read the same for both:

- A new local file goes up. If a different file has its name on the server, both are kept.
- A changed local file goes up as a new version of the node it was sent to, as long as that node
  still has the name; otherwise it becomes a new file at the old place.
- A file deleted locally stays on the server. A local rename or move is a new file at the new
  path; the old one stays.
- A file moved, renamed or deleted on the server is left alone until it changes locally, then it
  goes up by name again.
- Edits on the server never come down, and nothing in the local folder is ever changed or
  deleted by the app.
- When the mode is chosen for a folder that already has files, the user picks **Upload existing
  files** or **Only new files from now on** (the mobile "leave out" choice).

A user who wants the server to follow local deletes too keeps the folder on Two-way. An extra
"also delete on the server" switch would make Upload only a mirror; see open question 2.

### Download only

- Server changes come down as in Two-way: new files, edits, moves, renames and deletes (local
  deletes go to the system trash, as now).
- A local edit is never uploaded. The file gets a "Changed here, not uploaded" badge. When the
  server's copy changes later, the local edit is kept as a conflict copy next to it
  (`name (local copy).ext`; two-way sync has no local conflict copies today, because the server
  keeps the other side as a version) and the server version is written, so nothing local is lost
  and the folder converges on the server.
- A file deleted locally comes back on the next pass (the `restore_missing` path the plan already
  has for app-owned copies). A file created locally stays local with a "Not uploaded" badge.
- The folder menu gets **Discard local changes**, which moves edited and local-only files to the
  system trash and downloads the server's copies.

## How it fits `sync-core`

The planner already compares remote, local and base per path and produces `Action`s
(`plan.rs`). The direction is a filter on the planner's input and output, not a second engine:

| Mode | Planner change |
|---|---|
| `two_way` | None |
| `upload` | Remote-only changes compare as "unchanged" (the base stands in for the remote). `DeleteRemote` and `MoveRemote` are never produced: a missing local file only drops its base, a moved one is a new `Upload`. `Download`, `MoveLocal`, `CreateLocalDir`, `TrashLocal` and `RemoveLocalDir` are never produced |
| `download` | Local-only changes compare as "unchanged" for actions that would reach the server: no `Upload`, `CreateRemoteDir`, `MoveRemote` or `DeleteRemote`. A missing local file is downloaded again. A local edit with a remote change becomes "keep local as conflict copy, then download" |

Upload only could reuse mobile auto-upload's planner instead (`autoupload/plan.rs`, which compares
only size and mtime with what was sent). The plan keeps one engine on the desktop, because the
desktop sync already has hashing, move detection, chunked resumable uploads, the watcher, retries
and outage handling, and a second engine would need all of that twice. The rules above are the
same either way; the mobile scenarios become shared tests.

Store: the `mappings` table in the sync store gets a column.

```sql
ALTER TABLE mappings ADD COLUMN mode TEXT NOT NULL DEFAULT 'two_way'
    CHECK (mode IN ('two_way', 'upload', 'download'));
```

`Mapping` gains `mode: SyncMode`, and `Command::Map` carries it. Changing the mode of an existing
mapping keeps its bases, so nothing is uploaded or downloaded again:

- Two-way → Upload only or Download only: takes effect on the next pass.
- Upload only → Two-way: server changes made since then come down; local deletes made in Upload
  only (files that are on the server but not here, with no base) come down too. The dialog warns:
  "Files deleted on this computer while uploading only will be downloaded again."
- Download only → Two-way: local edits and local-only files go up. The dialog lists how many.

Nothing on the server changes: no new endpoint, field or event, so no new entry in
`shared/protocol/src/features.rs`. The mode is per device, stored on the desktop only, like the
mapping itself.

## Desktop UI

- **Syncing** page (`browser/syncing.rs`): each folder card shows its mode as a small label next
  to the path (`Two-way`, `Upload only`, `Download only`) with an icon (⇅, ↑, ↓).
- **Add a synced folder** dialog: a mode choice under the folder pickers, Two-way preselected,
  each with a one-line explanation. For Upload only, the "Upload existing files / Only new files"
  choice.
- The folder card's menu gets **Change direction…**, which opens the same choice with the
  warnings above.
- Badges: Upload only folders never show "Downloading"; Download only shows "Changed here, not
  uploaded" and "Not uploaded" on the files concerned.
- The tray and status summary count only the work each mode does.

## Testing

- `sync-core` unit tests per mode for every row of the planner table, plus the mode switches.
- The auto-upload scenarios of `docs/specs/mobile-sync.feature` run against Upload only (local
  delete stays local, edit after a server move becomes a new file, same name keeps both, leaving
  out existing files).
- `sync-core` e2e: Download only with a local edit and a server edit gives a conflict copy;
  a local delete comes back.
- Desktop: the add-folder dialog and Change direction.

## Phases

1. `SyncMode` in `sync-core`, store column, planner filters, tests.
2. Desktop UI: add-folder choice, card label, Change direction, badges.
3. Later: Download only "Discard local changes"; share the planner rules with mobile auto-upload
   so both run the same tests.

## Open questions

1. **Names.** "Upload only" and "Download only", or "Computer → Home Space" and
   "Home Space → Computer"?
2. **Local deletes in Upload only.** Keep them local always (like mobile auto-upload, the plan), or
   offer an "Also delete on the server" switch, which turns it into a one-way mirror?
3. **Local edits in Download only.** Keep them with a badge and a conflict copy when the server
   changes (the plan), or overwrite them with the server's copy straight away?
4. **Mobile.** Should the phones' offline (two-way) folders get the same choice later, or is
   auto-upload plus offline enough there?
