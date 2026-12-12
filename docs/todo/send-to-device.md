# Send files and folders to a device

Sending to a device works in every client; see [../send-to-device.md](../send-to-device.md) for
how it works. What is left is below.

## Browser notifications

The web client only notifies inside the app (a toast and the incoming list). A received transfer
should also show a browser notification, as the desktop shows an OS notification.

## Download automatically

"Download automatically from my own devices", a setting on the desktop: a transfer sent from
another device of the same user downloads as soon as it arrives, where a download started by hand
would go, without waiting for the user.

## Open questions

- **Several targets at once**: one transfer per device (bytes linked, not copied, between them),
  or leave it out?
- **Quota**: quotas exist now (`users.quota_bytes`). Transfer bytes count against nobody until
  the recipient saves them (`POST /transfers/{id}/save` checks the recipient's quota), and
  transfer uploads are left out of the sender's reserved bytes. Should a pending transfer count
  against the sender?
- **Free-space reserve**: refuse a transfer with 507 once [storage-limits.md](storage-limits.md)
  adds a reserve.
