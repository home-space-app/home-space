# Protected folders: what is left

## Problem

A protected folder is readable only on the user's own devices: the client encrypts names and
content end to end, and someone with the server and all its data cannot decrypt it without the
folder's security key (a FIDO2 key through `hmac-secret`) or its password. The server side,
`shared/vault-core`, `client_core::protected`, the web client (password folders only), the
desktop on Linux and Android are built: server feature `protected_folders`
(`server/migrations/postgres/0032_protected_folders.sql`, `0034`, `0036`),
`clients/desktop/src/protected/`, `clients/web/src/protected.rs`, Android
`ProtectedFolders.kt`, `SecurityKeyRing.kt` and `PhoneKey.kt`. What follows is what is still
missing.

Decisions that still drive the open work:

- Security keys are for the desktop and mobile apps only; the web client never holds a vault key
  and hands security-key folders to the desktop app through `home-space://`.
- Native clients speak CTAP2 `hmac-secret` directly, with the credential's stored RP id and the
  browser's PRF salt transform (`SHA-256("WebAuthn PRF" || 0x00 || input)`), always with user
  verification, so every client derives the same secret from the same key.
- Only hardware security keys: platform authenticators and synced passkeys are not offered.

## Desktop

- **Windows:** security keys are not offered (`security_key::SUPPORTED` is false there). Apps
  without admin rights cannot open FIDO devices directly, so the client must go through the
  Windows WebAuthn API (`webauthn.dll`, `windows` crate,
  `Win32::Networking::WindowsWebServices`), which shows the system PIN and touch prompt and
  supports `hmac-secret` for security keys. **Spike:** confirm the minimum Windows version, that
  the output matches what `ctap-hid-fido2` gets on Linux for the same credential, and how often
  it asks for the PIN. The `home-space` URL scheme registration (`reg add` at every start) is
  not tested on Windows either.
- **macOS:** not tried. A `home-space://` link to a running app arrives as an Apple Event
  (`kAEGetURL`), which the app does not handle yet (`tray/macos.rs` handles only the reopen
  event; `desktop/src/app_link.rs` handles the second start on Linux and Windows).
- **Not checked:** PIN protocol 2 on a real key; that the desktop's `ctap-hid-fido2` output
  matches Android's yubikit output for the same credential.
- **External-app save-back:** "Open with" decrypts into the private folder; changes made there in
  the other app are not encrypted and uploaded back.
- **On-demand files:** `clients/vfs-core` does not exist yet; when it does, it must leave out the
  folders `GET /protected` lists.

## All clients

- **Search inside an unlocked folder:** the server indexes nothing inside a protected folder, so
  the client should search the decrypted names in memory.
- **What the server cannot erase:** after protecting an existing folder, tell the user that
  server backups and snapshots, object storage versioning and freed disk blocks may still hold the
  old plaintext until they expire or are overwritten.
- **Recovery key as a QR code** for printing, beside the grouped Base32 text.
- **Export keys:** an emergency action, behind an unlock, that exports the folder's age identity,
  so a user can decrypt exported files with the standard `age` tool.
- **Old clients during a conversion** can still write plain files into a `protecting` folder.
  The conversion should make sure it encrypts anything that appeared meanwhile before
  `POST /protected/{id}/finish`.

## Android

- Replacing the vault key after losing a key (`POST /vault/rotate`,
  `client_core::protected::rotate_vault`, as the desktop does when a lost key is removed).
- Moving inside a protected folder, and selecting several rows inside one.
- Sharing or opening a decrypted file in another app: a temporary copy, deleted when the share
  sheet closes. Today such files open only in the app's own viewers.
- Locking a folder when the security key that unlocked it over USB is unplugged.
- **This phone as an encryption key** (`PhoneKey.kt`, `device_unlockers`): built, not yet tried
  on a phone.
- Signing in with an authenticator code in the app (the browser sign-in does it).

## iOS

Nothing is built yet.

- **Security keys:** Yubico's `yubikit-ios` (NFC, Lightning, USB-C) behind the same
  `Authenticator` trait through mobile-core. `ASAuthorization` security key APIs need an
  associated domain for the RP id, which cannot be listed at build time for self-hosted servers,
  so the raw CTAP2 path is the only one that works. **Spike** needed.
- **Protected folders** as on Android: lock badges, Unlock / Lock, auto-lock, protecting and
  unprotecting with the conversion, sealed names, encrypted uploads, "Delete for good", password
  folders (they need no extra hardware). Files open in the in-app viewers only; sharing a
  decrypted file to another app writes a temporary copy that is deleted when the share sheet
  closes.
- The file provider never shows protected folders.
- **This phone as an encryption key:** the same as Android's with a Secure Enclave key
  (`kSecAccessControlBiometryCurrentSet`); the Enclave has no HMAC, so a P-256 key agreement with
  a fixed public key per unlocker stands in.

## Testing

- End-to-end tests (`e2e/`) for protected folders: none yet. The `vault-core` software
  `Authenticator` lets them drive the security-key flow without hardware; the server takes no
  part in folder key ceremonies, so tests post unlockers as a client would.
- Cross-client check: a folder protected with a security key on the desktop opens on Android with
  the same key, and the other way round (manual, with a real YubiKey, before each release).

## Later

- **Write without a touch:** the folder's X25519 recipient is public, so a client could encrypt
  new files into a security-key folder without the key (for example mobile auto-upload into a
  protected "Scans" folder). Names would be sealed to the recipient instead of with AES-SIV and
  re-sealed on the next unlock.
- **Sharing a protected folder with another user:** wrap the folder secret to that user's vault
  public key.
- **Rollback detection:** a signed, versioned manifest per folder so a client notices when the
  server withholds or rolls back files.
- **Seal the root name:** it stays in clear for now (decided 2026-11-27), so the listing shows
  which folder is protected.
- **Security keys in the browser:** WebAuthn PRF would allow it, behind an opt-in per vault; left
  out (2026-11-27) so the vault key never meets code the server serves.
