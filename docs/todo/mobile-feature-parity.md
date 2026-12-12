# Mobile feature parity: what is left

## Problem

Android and iOS cover most of what desktop and web do. These rows still differ (checked in source
on 2026-12-12):

| Feature | Desktop | Web | Android | iOS |
| --- | --- | --- | --- | --- |
| Device list (rename, sign out devices) | Yes | Yes | Yes | Partial: list only (`ProfileView`) |
| Breadcrumb or parent navigation | Yes | Yes | Yes | Partial: back navigation only |
| Sort by name, size and date | Yes | Yes | Partial: folders first, then name | Partial: folders first, then name |
| Own storage usage | No | Yes (settings, sidebar) | No | No |
| Change password | Yes | Yes | Yes (Settings › Account) | No |
| Administration (server status, users, quotas) | No | Yes, for admins | No | No |

## Scope

Close the gaps for Android and iOS that the desktop and web clients already cover. New features
need their calls in `mobile-core` first, so both apps get them; `mobile-core` already has
`rename_device`, `sign_out_device` and `change_password`.

## Proposal

1. **iOS device actions**: rename and sign out devices from the device list, as Android does.
2. **Sort choice** on both apps.
3. **iOS breadcrumb trail.**

Keep parity by checking the table after each step.

## Open questions

- Should picking a whole folder to upload be added? Desktop has it; auto-upload covers the ongoing case.
