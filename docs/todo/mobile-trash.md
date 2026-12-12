# Recycle bin on mobile: what is left

The recycle bin works in both phone apps (Settings › Recycle bin, `mobile-core/src/trash.rs`) and in
the iOS File Provider, where Recently Deleted lists the bin and Delete Now deletes for good
(`FilesTrashUITests`). Two things are left.

## Recover in Files (iOS File Provider)

Files keeps Recover greyed out for binned items, whatever capabilities they carry
(`ProviderItem.capabilities` gives `.allowsReading`, `.allowsReparenting` and `.allowsDeleting`)
and whether or not the trash container was listed again after the delete. So the restore path in
`FileProviderExtension.modifyItem` (a move out of `.trashContainer` calls `restoreTrashed`, and
the item reports Lost & Found as its new parent) is never reached. Until it is, files are restored
from the app's Recycle Bin.

Find out what Files needs to offer Recover, so a binned item can be put back from Files.

## Restore to the original folder

The server restores binned files into Lost & Found only (`files/src/tree/bin.rs` `restore`).
Restore to the original folder when it still exists, falling back to Lost & Found. This is a
server change that web, desktop and both phones would follow, so it gets its own plan.
