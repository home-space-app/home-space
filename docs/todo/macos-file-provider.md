# macOS File Provider: on-demand files on the desktop

## Problem

On macOS the desktop client syncs chosen remote folders into chosen local folders
(`clients/desktop/src/sync.rs` on `sync-core`). Every file in a mapped folder is downloaded, so a
large library needs the same space on the Mac as on the server, and anything outside a mapping can
only be reached through the app's browser.

## Wanted

Home Space appears in Finder's sidebar, under Locations, like iCloud Drive or other cloud drives:

- The whole Home tree is visible, but a file takes no space until it is opened.
- Opening a file downloads it. macOS may remove the download again when space runs low, and the
  user can choose "Remove Download" or "Keep Downloaded" (pin) per file or folder.
- Any app can open, save, rename, move and delete files there, and changes from other devices show
  up without a manual refresh.
- Badges show what is not uploaded yet, and failures (offline, signed out, storage full) are shown
  by Finder.

## What exists

- **Desktop app.** iced, a plain Rust binary using `objc2`, `objc2-foundation` and `objc2-app-kit`
  on macOS. Bundle id `io.github.indomitable.home-space`. `build-release.sh macos` builds the
  `.app` by hand and signs it with `codesign --force --deep`, ad hoc unless `CODESIGN_IDENTITY`
  is set; `release.yml` builds it with `cargo bundle` (macOS 12.0 target) and makes an unsigned
  `.dmg` for arm64.
- **Session.** One refresh token, in the Keychain with the `keyring` feature or in a file without
  it (`clients/desktop/src/session.rs`). Refresh tokens are single use, and a replayed one ends the
  whole session.
- **Live updates and background.** The desktop keeps a websocket open
  (`clients/desktop/src/events.rs`) and gets `NodeCreated`, `NodeUpdated`, `NodeDeleted` and
  `TrashChanged`. Once its window is closed it keeps running in the menu bar (on by default), and
  it can start at login through a launch agent (off by default; `tray/macos.rs`,
  `autostart/macos.rs`, `background_prefs.rs`).
- **Extension sessions.** `POST /auth/device-sessions` with label `files` starts a second session
  for the same device, with its own refresh token; signing the app or the device out ends it. The
  iOS app uses it (`clients/mobile/iosApp/iosApp/ExtensionSessions.swift`, renewed after 25 days);
  the desktop does not yet.
- **iOS File Provider.** `clients/mobile/iosApp/FileProviderExtension/`, an
  `NSFileProviderReplicatedExtension` on `mobile-core` (`clients/mobile-core/src/provider.rs`:
  `changes`, `entry`, `upload_file`, `replace_file`). It already does what this plan needs from
  the extension itself: node ids as item identifiers, the recycle bin as the trash container
  (`ProviderItem`, `BinEnumerator`), folders listed with `list`, the working set on
  `GET /changes` with `gone` as `syncAnchorExpired`, `fetchContents` through `save_copy`
  (sha256 checked), new files uploaded with `keep_both`, edits by node id (an edit on a stale base
  goes in beside the newer file), rename, move, folders, delete to the bin and Delete Now, and the
  server-to-File-Provider error mapping (`providerError` in `ProviderSession.swift`). Only
  `ProviderSession.swift` imports UIKit, for the device name.
- **Swift bindings.** `clients/mobile-core/scripts/build-ios.sh` builds `HomeSpaceCore.xcframework`
  for iOS device and simulator only.

## Proposal

### Architecture

```
Home Space.app/
  Contents/MacOS/HomeSpace                      iced app (Rust), unchanged UI
  Contents/PlugIns/HomeSpaceFiles.appex/        File Provider extension (Swift, sandboxed)
    Contents/MacOS/HomeSpaceFiles               links HomeSpaceCore (mobile-core, static)
```

- **The extension is Swift**, built from the iOS extension's sources for macOS, with the device
  name taken without UIKit. Logic beyond the adapter stays in `mobile-core`, tested with
  `wiremock` on Linux CI.
- **No XPC to the main app.** The extension must work when the app is not running (Finder opens a
  file at login, Spotlight, another app saves). The app only talks to the system's
  `NSFileProviderManager`.
- **The main app stays Rust.** It adds and removes the domain, signals changes, and shows status: a
  handful of `NSFileProviderManager` calls through `objc2-file-provider` from a new
  `clients/desktop/src/file_provider.rs` (macOS only).

Rejected options:

| Option | Why not |
|---|---|
| `swift-bridge` instead of UniFFI | UniFFI is already set up for iOS, with async and generated Swift. |
| Extension calls the app over XPC | The app must be running; two IPC layers; no gain. |
| The whole desktop app in Swift | Rewrites the iced UI, against the decision to stay on iced. |
| macFUSE / FSKit | macFUSE needs a kernel or system extension and user approval; FSKit (macOS 15.4+) is for file systems on block devices, not cloud files. |

### Sessions and storage

- **A session of its own.** While signed in, the desktop app starts the extension's session with
  `POST /auth/device-sessions` (label `files`), as the iOS app does, and renews it before its
  30 days run out.
- **Hand-over.** The token goes into a Keychain item in a shared access group
  (`$(TeamID).io.github.indomitable.home-space.shared`). The extension rotates it itself and writes
  it back; the app only writes it once and deletes it on sign-out.
- **App Group container** `$(TeamID).io.github.indomitable.home-space` for what both read: the
  server URL, the user id, the device id, and the extension's own small SQLite (pending uploads and
  their upload ids). The team-id prefix avoids the macOS 15 prompt that `group.`-prefixed
  containers get outside the App Store (the iOS app uses `group.app.homespace`).
- **No shared sync database.** The extension doesn't open `sync-core`'s store.

### Domain

- One `NSFileProviderDomain` per signed-in account. Identifier: a hash of server URL and user id, so
  it is stable and has no slashes. Display name: "Home Space", or "Home Space – {server host}" when
  more than one account is signed in. Finder shows it at `~/Library/CloudStorage/HomeSpace-…`.
- The app adds it after sign-in when the user turns on "Show in Finder" (off by default in the first
  release, see Phases), and removes it on sign-out with `removeDomain(_:mode: .preserveDirtyUserData)`,
  which keeps unsynced files in a folder rather than deleting them.
- A session ended elsewhere (the listener gets `None`): the extension answers `notAuthenticated` and
  the app shows "Sign in again". The domain stays, so pinned files are not lost.
- Lost & Found: capabilities without delete, and no create or upload into it, as the clients
  already do. The iOS `ProviderItem` gives it the capabilities of any folder.

### Enumeration and changes

- **Large folders:** `enumerateItems` pages `GET /nodes?parent=`; the iOS extension lists a whole
  folder in one page.
- **Push:** the server has no APNs, so remote changes reach the extension in two ways:
  1. **The app is running:** on `NodeCreated`, `NodeUpdated`, `NodeDeleted` or `TrashChanged` from
     its websocket, it calls `signalEnumerator(for: .workingSet)` (and the trash container on
     `TrashChanged`), debounced to about one second. This is the main path, so the app should keep
     running in the menu bar.
  2. **The app is not running:** the system enumerates the working set when Finder shows the domain
     and from time to time. Changes are then late, never lost, because the journal is the source.

### Materialization and eviction

- **Resume:** a dropped download continues with `Range` from what has arrived; `save_copy` starts
  over today.
- **Large media (later):** `NSFileProviderPartialContentFetching` (macOS 12.3+) lets QuickTime read
  ranges without the whole file. It maps directly onto `Range`.
- **Eviction:** the system evicts on its own when space is low. "Remove Download" works with no
  code. Pinning ("Keep Downloaded") sets `contentPolicy = .downloadEagerlyAndKeepDownloaded` on
  the pinned item (macOS 14+); whether Finder offers the menu item itself or the extension adds it
  as a custom action is to be confirmed.
- **Thumbnails:** a `NSFileProviderThumbnailing` implementation can use the server's thumbnails once
  there is an endpoint for them; until then Finder thumbnails only downloaded files.

### Uploads and conflicts

- **Stale base:** the iOS extension compares the base version with the server's before an edit and
  uploads a stale one beside the newer file. A server precondition would make it atomic: an optional
  `if_version` on `CreateUpload` (with `node_id`), answering `409 conflict` when the file moved
  on. Proposed as an optional server change.
- **Packages and bundles** (`.app`, `.pages`, `.photoslibrary`) are folders to the server. They work
  as trees but are uploaded file by file; a half-uploaded package can be seen on other devices.
  Exclude `.photoslibrary` and similar through `excludedFromSync` in the first version.
- **Big files:** the upload session is kept in the extension's SQLite so a killed extension resumes
  it, and the extension reports upload progress on the `Progress` the call returns
  (`send_file` in `provider.rs` discards it today).

### Recycle bin

The iOS sources map Finder's trash to the server bin: moving to the trash is `DELETE /nodes/{id}`,
deleting from it purges, and a move out of it restores into Lost & Found. On iOS, Files greys out
Recover for these items; whether Finder offers Put Back is to be checked.

### Storage quota

- After `TrashChanged` or a purge, the app signals the working set so uploads that failed with
  `insufficientQuota` are retried.

### Relation to folder sync

The File Provider and `sync-core` folder mappings do the same job in different ways. Both stay:

- The File Provider is for browsing everything with little disk use; folder sync is for folders that
  must always be complete on disk in a place the user chooses (for tools that dislike
  `~/Library/CloudStorage`, such as some backup or build tools).
- A mapping whose local folder is inside the domain's folder is refused, the same way
  `layout::conflict` (`clients/sync-core/src/layout.rs`) refuses nested mappings today.
- Linux and Windows keep folder sync only. (Windows Cloud Files API would be the counterpart there,
  a separate plan.)

### Packaging, signing and notarization

The extension needs real signing; an ad-hoc signed `.appex` is not loaded by the system.

- **Apple Developer Program** membership (paid) is needed, for a Developer ID Application
  certificate and a team id.
- **Build:** a new XcodeGen spec `clients/desktop/macos/project.yml` with one target, the
  `HomeSpaceFiles` app extension (`com.apple.fileprovider-nonui`), deployment target macOS 13. The
  Rust app stays outside Xcode. `build-release.sh macos` then:
  1. builds `mobile-core` for `aarch64-apple-darwin` and `x86_64-apple-darwin` and adds a macOS slice
     to `HomeSpaceCore.xcframework` (`build-ios.sh` gains a `--macos` option or a sibling
     `build-macos.sh`),
  2. builds the `.appex` with `xcodebuild`,
  3. assembles the `.app` as today and copies the `.appex` into `Contents/PlugIns/`,
  4. signs inside-out, without `--deep`: the `.appex` with its entitlements, then the app with its
     own, both with `--options runtime` (hardened runtime) and a timestamp,
  5. makes the `.dmg`, signs it, notarizes it with `xcrun notarytool submit --wait`, and staples it.
- `release.yml` switches from `cargo bundle` to `build-release.sh`, since `cargo bundle` can't add
  the extension.
- **Entitlements, app:** `com.apple.security.application-groups`, `keychain-access-groups`. The app
  itself stays unsandboxed (folder sync needs any path).
- **Entitlements, extension:** `com.apple.security.app-sandbox`, `com.apple.security.network.client`,
  the same application group and keychain access group.
- **Provisioning profiles:** `keychain-access-groups` is a restricted entitlement, so both targets
  need a Developer ID provisioning profile embedded (`embedded.provisionprofile`). Profiles are made
  in the developer portal for the two bundle ids, with App Groups enabled.
- **Bundle ids:** `io.github.indomitable.home-space` and
  `io.github.indomitable.home-space.files`. The Flatpak id is `app.home_space.HomeSpace` and the iOS
  ids are `app.homespace.ios` and `app.homespace.ios.files`; changing the macOS id now is cheaper
  than after users have a domain (see open questions).

### CI

- **Pull requests:** a macOS job builds the extension unsigned (`CODE_SIGNING_ALLOWED=NO`) to catch
  Swift and binding breaks.
- **Release:** the macOS job imports the certificate into a temporary keychain, installs the
  profiles, signs, notarizes and staples. Notarization adds a few minutes.
- **Secrets:** `MACOS_CERTIFICATE_P12_BASE64`, `MACOS_CERTIFICATE_PASSWORD`, `APPLE_TEAM_ID`,
  `MACOS_PROFILE_APP_BASE64`, `MACOS_PROFILE_EXTENSION_BASE64`, and an App Store Connect API key for
  `notarytool` (`APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID`, `APPLE_API_KEY_P8_BASE64`). Without them
  the release builds the app as today, without the extension, like unsigned APKs.
- **Universal:** the release only builds arm64. The extension and `mobile-core` slice follow the
  same matrix; `--universal` keeps working through `lipo` for both binaries.
- Nothing of this can be built or tested in the cloud container; it needs a Mac or the macOS
  runner.

### Phases

1. **Core.** The macOS slice of the xcframework; download resume with `Range`; upload state that
   survives a killed extension.
2. **Domain.** The iOS extension built for macOS; the desktop app starts the extension's session,
   adds and removes the domain and signals on websocket events. Behind a "Show in Finder" setting,
   off by default. Signed builds by hand on a Mac.
3. **Release.** Quota retry signalling, upload progress, `excludedFromSync` for packages, the
   nested-mapping check. Signing and notarization in `release.yml`.
4. **Polish.** Pinning, partial fetches for media, thumbnails, paged folders, the `if_version`
   precondition, then default on.

## Platform details not yet confirmed

From Apple's reference pages and other cloud drives, not tried on a Mac:

- That a Developer ID (non-App Store) app can ship a File Provider extension with a Developer ID
  provisioning profile for `keychain-access-groups`. Dropbox, Google Drive and OneDrive do, but the
  exact profile steps should be tried before phase 2.
- That the team-id-prefixed App Group avoids the macOS 15 container prompt for both an unsandboxed
  app and a sandboxed extension.
- How often macOS enumerates the working set on its own when the app is not running.
- Which macOS version first offers "Keep Downloaded" for third-party domains, and how.
- Whether macOS 15 asks the user to allow the extension in System Settings (Login Items &
  Extensions) before the domain appears, and how the app should guide them.
- Whether the Rust tokio runtime and reqwest inside the extension behave under the extension's
  lifecycle (the system may suspend or kill it between calls). Upload state must survive a kill.
- That `objc2-file-provider` covers `addDomain`, `removeDomain(mode:)` and `signalEnumerator`
  completely enough for the app.

## Open questions

- **Developer account:** is there (or will there be) an Apple Developer Program membership? Without
  it the extension can't be signed and won't load, even for local testing beyond Xcode's
  development signing.
- **Bundle id:** keep `io.github.indomitable.home-space` on macOS, or move to `app.homespace…` to
  match the iOS and Flatpak ids, before the first release with the extension?
- **Folder sync:** keep folder mappings next to the File Provider on macOS (proposed), or replace
  them there?
- **Start at login:** turn it on by default when the domain is on, so remote changes appear at once?
  Proposed: yes.
- **Minimum macOS:** 13 for the extension (proposed; pinning needs 14), while the app keeps 12?
- **Precondition:** add `if_version` to uploads, or keep the client-side check everywhere?
- **Shared with me:** show files shared with the user as a folder in the domain, or leave them out
  of Finder for now? Proposed: leave out.
