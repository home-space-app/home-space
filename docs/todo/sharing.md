# Sharing files and folders: what is left

Sharing works in every client, read-only. A share holds several items (`share_items`) and is
reached through `share_links` (anyone with the link, optionally with a password) or `share_users`
(named users), see migrations `0021_shares.sql` and `0022_share_users.sql`. The rules live in
`ShareService` (`server/crates/shares`). What follows is not built yet.

## Group recipients

Share with a group as well as with users. This needs the groups from `admin-panel.md`: a group
recipient next to `share_users`, and a recipient picker that offers groups. A group member sees
the share under "Shared with me" like a named user does.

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
