# Sharing files and folders: what is left

Sharing works in every client, read-only. A share holds several items (`share_items`) and is
reached through `share_links` (anyone with the link, optionally with a password) or `share_users`
and `share_groups` (named users and user groups), see migrations `0021_shares.sql`,
`0022_share_users.sql` and `0042_share_groups.sql`. A share with a group is for whoever is a member
at the time. The rules live in `ShareService` (`server/crates/shares`). What follows is not built
yet.

## Group recipients on mobile

The web and desktop clients share with groups (`groups` in `CreateShare` and `UpdateShare`). The
mobile apps show members what is shared with their groups, but their share forms neither offer nor
show groups yet (`clients/mobile-core/src/shares.rs`). Changing the people of such a share there
keeps its groups.

## Events

- `share_changed` for the owner and `shared_with_me_changed` for recipients, so the share lists
  update without reloading. Neither exists in `protocol::Event` yet.

## Limits and clean-up

- Rate-limit the token lookups of `/public/shares/{token}` (and below) per IP, so tokens cannot be
  guessed by brute force. Today only wrong link passwords are limited (`unlock`).
- A background task deletes shares that expired more than 30 days ago. Expired shares are refused
  but never removed.

## Open questions

- Write access (recipients uploading into a shared folder)? Left out so far; the `permission`
  columns (`CHECK (permission IN ('read'))`) make room for `'write'`. With write access, it matters
  whose quota the uploaded bytes count against.
- Should shares made by OIDC users be limited (e.g. only user shares) by a config flag?
- Download counter / access log per share?
