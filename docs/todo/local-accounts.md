# Local accounts: two-factor sign-in and passkeys

Two-factor sign-in with an authenticator app and recovery codes, passkeys and security keys,
re-confirming sensitive changes, and browser sign-in for the native apps are in place (features
`two_factor`, `passkeys`, `reauthentication` and `browser_login`; `auth::AuthService`,
`server/migrations/postgres/0029_session_auth.sql` to `0031_webauthn.sql`). What is left is the
tenant's second-factor policy, the check of the provider's `amr` for single sign-on users, the
1.0.0 cleanup, and a few follow-ups.

Each step is a release on its own and adds its feature name to `shared/protocol/src/features.rs`.

## Policy and administration (step 5)

Per tenant, in the `tenants` table (no secrets, so it fits the database):

| Setting | Values | Default |
|---|---|---|
| `mfa_policy` | `optional`, `admins`, `everyone` | `optional` |
| `passkey_login` | on / off | on (when the public URL is HTTPS or `localhost`) |

- Optional for everyone by default (decided 2026-11-25); an administrator can require it.
- With `admins` or `everyone`, a user without a second factor who signs in with a password gets a
  session limited to enrolling one (`403 second-factor-setup-required` everywhere else), so they
  are guided through it instead of being locked out. A passkey sign-in already satisfies it.
- Removing the last second factor while the policy requires one is refused.
- With `HOMESPACE_PASSWORD_LOGIN=false`, passkey sign-in stays on for local accounts (decided
  2026-11-25: "off" turns off passwords only). `passkey_login` is the way to turn passkeys off
  too.
- An administrator's security settings screen in the web client: who must use a second factor,
  how long sessions last (today the server-wide `HOMESPACE_REFRESH_TTL_SECS`, 30 days), and how
  often the second factor is asked again. These settings replace a separate "remember this
  device" (decided 2026-11-25).
- Migration for both databases (`server/migrations/postgres` and `server/migrations/sqlite`):

```sql
ALTER TABLE tenants ADD COLUMN mfa_policy TEXT NOT NULL DEFAULT 'optional'
    CHECK (mfa_policy IN ('optional', 'admins', 'everyone'));
ALTER TABLE tenants ADD COLUMN passkey_login BOOLEAN NOT NULL DEFAULT true;
```

- New problem types in `shared/protocol/src/problem_type.rs` and `docs/api-errors.md`:
  `second-factor-setup-required` (403) and `sso-mfa-required` (403).

## Single sign-on users

Provider users get no local factors; 2FA and passkeys are the provider's job, and HomeSpace can
neither require them nor show them. Left:

- `HOMESPACE_OIDC_REQUIRE_MFA=true` (per tenant): the ID token must carry an `amr` with `mfa`,
  `otp`, `hwk` or `swk`, else the sign-in is refused with `sso-mfa-required`. Auth0 sends
  `amr: ["mfa"]` when MFA ran; Keycloak only with a configured mapper, so the default stays off.
  The admin docs say how to set up each.
- The session records `oidc` plus the provider's `amr` (today only `oidc`,
  `auth::sessions::OIDC_METHOD`), so the admin pages can show "2FA: by provider" or "2FA: not
  reported".
- A feature comparison should mark 2FA and passkeys **partly supported** with a provider: they
  work, but only when the provider offers them.

## 1.0.0 (step 6)

- Remove the native password form from desktop, Android and iOS, and the apps' password path of
  `/auth/login`; apps then sign in only through `/auth/browser/start`. The web page keeps using
  `/auth/login` with `two_step`. This is a breaking change, so it belongs to the major version
  (`docs/versioning.md`).

## Later

- Adding a factor, removing one and using a recovery code are logged (`tracing::info!`); send
  them to the user's other devices once notifications exist for it, and by e-mail once the server
  sends e-mail (step 7).
- One RP id per tenant (option C): its public URL's host, with the other names allowed through
  [related origins](https://w3c.github.io/webauthn/#sctn-related-origins)
  (`/.well-known/webauthn`). It changes only `api::browser::WebAuthnSites`, and would keep
  passkeys working when a tenant's primary domain moves (`docs/todo/multi-tenancy.md`). Chrome
  and Safari support it, Firefox not yet.
- Drop the `crypto-glue` git patch in `server/Cargo.toml` once `crypto-glue` 0.2.3 is on
  crates.io.

## Testing

- `auth` unit tests for the policy states, and API tests for forced enrolment and
  `HOMESPACE_OIDC_REQUIRE_MFA`.
- Web e2e (Playwright): TOTP enrolment and sign-in from a fixed clock. Passkeys are covered by
  `e2e/tests/web/passkeys.spec.ts`.

## Open questions

1. **Servers without the web client after 1.0.0.** Apps sign in only in the browser from 1.0.0
   (decided 2026-11-24). For a server run without `HOMESPACE_WEB_ROOT`, should the server then
   ship a minimal built-in sign-in page, or simply require the web client (recommended: require
   it, the Docker image and `homespace-ctl install` have it)?
2. **Scope of "local accounts".** Should this plan also cover invitations (an admin sends a link,
   the user picks their password and adds a passkey) instead of the admin choosing the password?
