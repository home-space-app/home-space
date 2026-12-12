# Mobile native file provider

## Problem

Home Space is a location in the system file pickers on both platforms: `HomeSpaceDocuments`, a
`DocumentsProvider` on Android (`clients/mobile/androidApp`), and `FileProviderExtension`, an
`NSFileProviderReplicatedExtension` on iOS (`clients/mobile/iosApp`). What is left is below.

## Android

The provider opens files (online only: it downloads with `saveCopy` into `cacheDir/documents`
and hands over a descriptor), saves new files through the upload queue, and creates folders.
Still open:

- **Editing an existing file in place** (`FLAG_SUPPORTS_WRITE` on files). Writes spool to a local
  file, since the upload needs the size, and mode `rw` downloads first. The upload starts when
  the descriptor closes, as WorkManager work, so it outlives the caller. iOS replaces content by node id
  (`replace_file`), so a file moved meanwhile is followed.
- **Delete, rename and move.** Delete goes to the recycle bin, as everywhere else.
- **Offline reads**: serve an existing offline copy when the server can't be reached, as
  `open_copy` does.
- **Thumbnails, search, recents and tree access** (`FLAG_SUPPORTS_IS_CHILD`).
- **Sign-out:** revoke granted URIs where possible. The roots, the metadata cache and the
  saved-file records are already cleared (`HomeSpaceDocuments.sessionChanged`).
- **Known:** the upload worker's foreground notification is refused when it starts with another
  app in front. WorkManager logs a warning, and the upload still runs as plain work.

Alternatives for reading, for later: a pipe, for mode `r` only (it starts at once but can't
seek), or `StorageManager.openProxyFileDescriptor`, which can seek with the `Range` requests the
server's downloads now accept.

## iOS

Still open:

- **Recover in Recently Deleted.** Files keeps Recover greyed out for items in the trash
  container, even with every capability set, so restoring is done in the app's Recycle Bin. Find
  out why.
- **Thumbnails** and **search**.
- **A real device check** of the extension's memory and of reqwest inside it.

## Both platforms

- **Unsent writes on sign-out.** The sign-out warning (`unsentEdits`) covers only two-way sync's
  offline edits. It should also name files saved through the provider that are not uploaded yet:
  still in the upload queue on Android, or held by the extension on iOS, where removing the domain
  deletes all its files, including those.

## Platform details not yet confirmed

From Apple and Android reference pages, but not tried on a device:

- That common email apps accept a slow `openDocument`, and don't require a seekable descriptor or
  time out. A long block may freeze a caller that opens on its main thread. The provider blocks
  with no size limit and relies on cancelling; a limit with a clear error is the fallback.
- The memory limit of the iOS extension. Apple gives no figure that I found, and a forum post
  mentions 20 MB. This matters for a Rust client with its own runtime, and for chunk sizes.
- How long an iOS extension may run during an upload, and whether reqwest works there at all.
