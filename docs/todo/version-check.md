# Version check

## Problem

The compatibility check (green, yellow, red against the signed-in server) and the "New version
available" toast are in every client; see [../versioning.md](../versioning.md) for the rules.
What is left is coverage end to end, a stub releases URL on mobile, and a fix on the site.

## e2e

- A spec in `docs/specs/version-check.feature` and its tests: same, warning (an old client), and
  error (a client requiring a feature that a test server leaves out).
- The new version toast against a stub releases URL: shown, close shows it again after a reload,
  Skip does not, and a newer stub release shows it again.

## Mobile releases URL

`HOMESPACE_RELEASES_URL` only points the desktop app at a stub
(`clients/desktop/src/update_prefs.rs`). `mobile-core`'s `new_version` already takes a
`releases_url`, but Android (`VersionUi.kt`) and iOS (`VersionViews.swift`) pass none. Make it a
build-time setting on both, so tests and e2e can point them at a local stub instead of GitHub.

## Site

The update section of the site (`https://home-space.app/docs/#update`, the page the web toast's
**How to update** opens) still pins `homespaceapp/home-space:0.2` in its example; fix it.
