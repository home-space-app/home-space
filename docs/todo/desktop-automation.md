# Desktop automation: an API for AI agents and end-to-end tests

> **Status (2026-12-09):** plan only.

## Problem

The desktop client is built with iced 0.14, which has no accessibility tree yet: screen readers,
UI Automation (Windows), AT-SPI (Linux) and NSAccessibility (macOS) see one opaque window. So
neither an AI agent nor a coded UI test can find "the Share button" or read "the file list" the
way they can in the web client (Playwright) or on Android (Appium, `e2e/tests/android`). Today the
desktop is tested only in-process: about 500 unit tests, some of them rendering a single view
with `iced_test::simulator` and finding text in it (`browser/tests.rs`, `login.rs`,
`transfers.rs`). Nothing tests the running app as a whole against a real server, and an agent can
drive it only by looking at screenshots and moving the mouse.

[Rex](https://flaviocopes.com/rex/) (Superlogical, Mitchell Hashimoto) shows the other way: the
app itself publishes what it can do (`rex ls`, `rex split`, `rex send`, `rex capture`, JSON
output, a Lua API), so an agent calls operations instead of guessing pixels. The same idea fits
here because an iced app already has the right shape: every user action becomes a `Message`, and
all state lives in `App`.

## Goal

- A **local, opt-in control API** on the running desktop app: list what is on screen, read the
  app's state, perform actions, wait for something to happen, take a screenshot.
- The same API used by **end-to-end tests** (in CI against the compose server, like the web and
  Android suites) and by **AI agents** (through an MCP server, so Claude Code and others can use
  it without glue).
- **Off by default**, local only, behind a token, and unable to do anything the signed-in user
  could not do by hand.
- Little cost to the app: no fork of iced, no rewrite, no new GUI toolkit.

Non-goals: real accessibility for screen readers (that has to come from iced, see D7), remote
control over the network, recording macros for end users.

## What iced offers today (0.14)

| Piece | What it does | Usable in the running app? |
|---|---|---|
| `iced_test::Simulator` | Lays out one `Element`, finds widgets with selectors, clicks, types, snapshots | No: its own widget tree, fresh widget state. We use it in unit tests already |
| `iced_test::Emulator` + `.ice` files | Runs a whole `Program` headless (update, tasks, subscriptions), plays instructions (`click "Share"`, `type "abc"`, `expect "Done"`) | No: replaces the window. Good for CI; the `.ice` syntax is marked very experimental |
| `tester` feature (`iced_tester`) | Records interactions into `.ice` files in a window | Dev only |
| `widget::selector::find` / `find_all` | Runs a selector over the **live** widget tree, as a `Task`; gives text, text inputs, ids and bounds | **Yes** |
| `window::screenshot` | Captures the live window as RGBA | **Yes** |
| `debug` feature, `comet`, devtools, time travel | Inspects messages and timings | Dev only, no control |
| Accessibility (AccessKit) | Not in upstream iced. An old WIP PR (#1849) and third-party forks exist | No |

There is no public way to inject synthetic mouse or keyboard events into a live iced window. So
a live API has to act on **messages**, not pixels; pixel-level input is only possible headless
(Emulator) or through the OS (xdotool, ydotool, SendInput, CGEvent).

## Options

### A. Screenshots and OS input ("computer use")

An agent looks at screenshots and clicks with OS input. Works today with no code.

- \+ Nothing to build; tests the real pixels.
- − Slow, flaky, breaks on every restyle, theme and window size. Wayland blocks synthetic input
  and screen capture for ordinary clients (portals ask the user). No way to read state, so tests
  can only compare images. Not a base for a test suite.

### B. Headless end-to-end tests with `iced_test::Emulator`

Run `App` headless in `cargo test`, against a wiremock or the compose server, and play
instructions or Rust steps (`click("Share")`, `expect("Link copied")`).

- \+ Real widget tree, real layout, real `update` and tasks; deterministic; runs in CI without a
  display; clicks go through widgets like a user's would.
- − Only in tests (not an agent API). `App::new` touches the tray, the keyring, the app-link file
  and `window::open`, which need seams to run headless. The `.ice` format may change in 0.15.

### C. In-process control server (recommended, together with B)

A small server inside the app, enabled by a setting or a flag, that speaks JSON over a local
connection and maps requests to an **`Automation` command enum** that the app turns into its own
messages. It also answers with a **state snapshot** (a serialisable view of `App`), the **live
widget tree** (`selector::find_all`) and a **screenshot** (`window::screenshot`). An MCP bridge
(`HomeSpace mcp`, stdio) exposes the same commands as tools for agents.

- \+ Works on the real, signed-in app on every platform, including Wayland and Flatpak; fast;
  reads state instead of pixels, so tests assert on data ("`report.pdf` is selected"), not on
  looks; one API for tests and agents.
- − Acts on intent, not on widgets: a test that says `share(node)` does not prove the Share
  button is visible and wired. Needs a curated command list that grows with the app (D3). A new
  local attack surface, which must be designed carefully (D5).

### D. Fork iced or use a fork with AccessKit

- \+ Real accessibility, and agents and OS automation tools could use it.
- − A fork of the whole toolkit to maintain against upstream; still no stable testing story; the
  forks are young. Rejected; revisit when upstream iced ships accessibility (D7).

**Recommendation:** C for agents and the running app, B for headless widget-level tests in CI,
sharing the command enum and the state snapshot. C's "UI tree" command (D4) closes most of the
"is the button there?" gap by letting a test find a widget and then activate the command behind
it.

## Design choices

### D1. Where the server lives

An `automation` module in `clients/desktop`, started as one more entry in
`App::subscription` (like `app_link::listen`). Requests arrive as a `Message::Automation(Request,
Reply)` where `Reply` is a oneshot sender; `App::update` handles it on the UI thread, so it sees
exactly the state the user sees, with no locks. Answers that need a `Task` (widget tree,
screenshot, waiting for a load) send the reply when the task finishes.

### D2. Transport: reuse the app-link pattern

`app_link.rs` already runs a localhost TCP listener with a random token in a private file
(`0600`) under the data dir. The automation server uses the same pattern with its own port and
token file (`automation.json`: port, token, pid, app version), and newline-delimited JSON-RPC 2.0
(`{"id":1,"method":"open","params":{"path":"/Photos"}}`).

- Why not a Unix socket / named pipe: works on all three platforms the same way, same code we
  already trust, easy from Playwright/Node and Python. A Unix socket on Linux/macOS is an option
  later (D5).
- Why not HTTP: no need for a web stack in the app; JSON-RPC lines are simpler and match MCP.
- One connection at a time; a second client is refused with a clear error.

### D3. Commands: a curated `Automation` enum, not raw `Message`s

Raw messages cannot be exposed: many carry results (`Loaded(_, Result<Listing, ApiError>)`),
`Placement`s, viewports or file paths from dialogs, and injecting them would let a client fake
server answers. Instead:

```rust
pub enum Command {
    // Navigation
    Open { path: String },            // or node id; "/Photos/2026"
    OpenPage { page: Page },          // files, shared, trash, devices, transfers, settings, ...
    Back, Refresh,
    // Selection and actions on the current folder
    Select { names: Vec<String> }, SelectAll, ClearSelection,
    Act { action: Action, names: Vec<String> }, // download, delete, rename, move, share, ...
    NewFolder { name: String },
    Upload { local_paths: Vec<PathBuf>, to: Option<String> }, // skips the file dialog
    Search { query: String },
    // Dialogs
    Fill { field: String, value: String }, Confirm, Cancel,
    // Generic UI (D4)
    Press { text: String }, Type { text: String }, Key { key: Key },
    // Observation
    State, Tree, Screenshot,
    WaitFor { condition: Condition, timeout_ms: u64 }, // idle, text visible, transfer done
}
```

Each command is translated to the same message the button would send (`Act(Action::Delete)`
after `Toggle(id)`), so behaviour stays in one place. Native file dialogs are replaced by
explicit paths. Commands are versioned with the app; `hello` returns the app version and the
list of commands, so an agent can discover them (Rex-style self description).

### D4. Seeing the UI: state snapshot and live widget tree

- **`state`**: a `serde::Serialize` view built from `App`: screen (login/browser), signed-in
  user and server, page, current path, listing (name, kind, size, modified, selected), open
  dialog and its fields, menus, transfers with progress, sync status, notices and errors. This
  is what tests and agents mostly read; it does not change when the layout changes.
- **`tree`**: `widget::selector::find_all` with a selector that collects every text, text input
  and widget with an id, with bounds and visibility. Gives an agent "what is on screen" without
  a screenshot, and lets a test check that a label is visible.
- **`press { text }`**: find the target in the live tree, then build an `iced_test::Simulator`
  of the current `view()` at the window size, click the same text there, and feed the produced
  messages to `update`. This goes through the real button's `on_press`, so it proves the wiring.
  Limits: the simulator has fresh widget state (scroll offset, text input contents, open
  pick lists), so it is reliable for buttons and links, not for text inputs or scrolled lists;
  those use the semantic commands. To make widgets addressable without depending on labels
  (which may be translated later), add `widget::Id`s to the main controls as we touch them.
- **`screenshot`**: `window::screenshot`, returned as PNG (base64), for agents and for failure
  artefacts in CI. Requires the window to be open (not in the tray).

### D5. Security

The API can do everything the signed-in user can, including deleting files, sharing them
publicly, and downloading protected (decrypted) files. So:

- **Off by default.** Enabled only by `HOMESPACE_AUTOMATION=1` or `--automation` at start, or
  by a switch in Settings → Advanced that lasts until the app quits (never persisted silently).
  Release builds show a visible banner ("Automation is on", with a Stop button) while it runs.
- **Local only:** bound to `127.0.0.1`, never `0.0.0.0`; no option to change that.
- **Token:** 32 random bytes per run, in a `0600` file (Windows: the user's profile ACL, as
  `app_link` does); compared in constant time; the file is deleted on exit. Any process running
  as the same user can read it: that is the same trust boundary as the session file and the
  keyring, and is accepted.
- **Scopes:** the token file carries a scope chosen when enabling: `read` (state, tree,
  screenshot, navigation) or `full`. MCP defaults to `read` unless started with `--full`.
- **Never through the API:** signing in with a password or second factor, passkeys and
  security-key touches, showing or exporting recovery keys, changing the server URL, revoking
  devices, deleting the account. These stay human-only. Tests sign in by giving the app a
  pre-made session (test-only env var in debug builds) or by the existing SSO/test-user path.
- **Logged:** each command is written to the app log with its source, so a user can see what an
  agent did.
- Rex is a warning here: its docs show the CLI running commands on remote hosts, and reviewers
  call that a real attack surface. We expose no shell, no file reads outside explicit upload
  paths, and no network beyond loopback.

### D6. MCP bridge for agents

`HomeSpace mcp [--full]` (the same binary, no window) reads the token file, connects to the
running app, and serves MCP over stdio with one tool per command, generated from `hello`. A user
adds it to Claude Code with `claude mcp add home-space -- HomeSpace mcp`. Flatpak:
`flatpak run app.home_space.HomeSpace mcp` works because both run in the same sandbox and data
dir.

### D7. Accessibility stays a separate track

The API is for agents and tests, not for screen readers. When upstream iced ships AccessKit
support, the `widget::Id`s added in D4 become accessible names, and OS automation (UI
Automation, AT-SPI, Appium's Mac2/Windows drivers) becomes a second way to test. Re-check at each
iced release.

### D8. End-to-end tests

- **Headless (B):** `clients/desktop/tests/e2e/*.rs`, using `iced_test::Emulator` with `App`,
  against wiremock for fast flows and the compose server in the nightly job. Needs seams in
  `App::new` for the tray, keyring, app-link and window (a `Platform` trait with a test
  implementation). Steps written in Rust (`click("Share")`, `expect("Link copied")`), not `.ice`
  files, until the format settles.
- **Live (C):** `e2e/tests/desktop/*.spec.ts` with a small Node client (`e2e/clients/desktop`)
  that starts the app built with `--features automation-test`, waits for the token file, and
  calls commands. Runs on Linux in CI under Xvfb/weston headless (wgpu falls back to software,
  tiny-skia). This also enables **cross-client** tests in `e2e/tests/cross`: upload on desktop,
  see it on the web; send to device from Android, receive on desktop.

## Phases

1. **Seams and headless tests.** `Platform` trait for tray/keyring/app-link/window, Emulator
   harness, 5 flows (sign in with session, browse, upload, share link, delete and restore from
   trash). No public surface.
2. **Control server, read scope.** `automation` module, token file, `hello`, `state`, `tree`,
   `screenshot`, navigation commands, banner and Settings switch.
3. **Full scope and MCP.** Actions, dialogs, `press`, `wait_for`, `HomeSpace mcp`, docs page.
4. **Live e2e in CI.** `e2e/clients/desktop`, Linux job under a headless compositor, cross-client
   tests.
5. **Ids and accessibility.** `widget::Id`s on main controls; adopt iced accessibility when it
   lands.

## Open questions

1. **How to enable it.** Env var/flag only (developers and CI), or also the Settings switch for
   everyday users who want to drive the app from an agent? Proposal: both, Settings switch
   showing the banner.
2. **Release builds.** Ship the server in release builds (needed for agents on the user's real
   app) or only behind a cargo feature (tests only)? Proposal: in release builds, off by
   default, `read` and `full` scopes; the pre-made-session sign-in only in debug builds.
3. **Protected folders.** Should `full` scope be allowed to open and download files from an
   unlocked protected folder, or should protected folders be invisible to the API altogether?
   Proposal: listing visible, content download blocked.
4. **Transport.** TCP on loopback with a token (same as app-link) everywhere, or a Unix socket on
   Linux/macOS (permissions by the file system) and a named pipe on Windows?
5. **Scope of `press`.** Is the simulator-based click (D4) worth it, given its limits with
   scrolled lists and text inputs, or should tests rely on semantic commands plus `tree`
   assertions only?
6. **Headless e2e first or control server first?** Proposal: headless first (phase 1) because
   it adds tests without new attack surface, unless agent control is the main need.
