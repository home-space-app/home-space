CREATE TABLE tenants (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    disabled_at TEXT CHECK (disabled_at GLOB '????-??-??T??:??:??.??????Z'),
    delete_at TEXT CHECK (delete_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

INSERT INTO tenants (id, name) VALUES (1, 'Default');

CREATE TABLE tenant_domains (
    domain     TEXT PRIMARY KEY CHECK (domain = lower(domain) AND length(domain) BETWEEN 1 AND 260),
    tenant_id  INTEGER NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1))
) STRICT;
CREATE UNIQUE INDEX tenant_domains_primary ON tenant_domains (tenant_id) WHERE is_primary;
CREATE INDEX tenant_domains_tenant_idx ON tenant_domains (tenant_id);

CREATE TABLE users (
    id              BLOB PRIMARY KEY,
    tenant_id       INTEGER NOT NULL REFERENCES tenants (id) ON DELETE RESTRICT,
    username        TEXT NOT NULL CHECK (length(username) BETWEEN 1 AND 64),
    password_hash   TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    is_admin INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1)),
    disabled_at TEXT CHECK (disabled_at GLOB '????-??-??T??:??:??.??????Z'),
    quota_bytes     INTEGER CHECK (quota_bytes IS NULL OR quota_bytes >= 0),
    delete_at TEXT CHECK (delete_at GLOB '????-??-??T??:??:??.??????Z'),
    webauthn_handle BLOB UNIQUE,
    CONSTRAINT users_tenant_username UNIQUE (tenant_id, username),
    UNIQUE (tenant_id, id)
) STRICT;
CREATE INDEX users_delete_at_idx ON users (delete_at) WHERE delete_at IS NOT NULL;

CREATE TABLE user_identities (
    tenant_id  INTEGER NOT NULL,
    issuer     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    user_id    BLOB NOT NULL,
    email      TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    PRIMARY KEY (tenant_id, issuer, subject),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX user_identities_user_idx ON user_identities (user_id);

CREATE TABLE nodes (
    id         BLOB PRIMARY KEY,
    owner_id   BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    parent_id  BLOB REFERENCES nodes (id) ON DELETE CASCADE,
    kind       TEXT NOT NULL CHECK (kind IN ('folder', 'file')),
    name       TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 1387 AND instr(name, '/') = 0 AND instr(name, '\') = 0 AND name NOT IN ('.', '..')),
    size       INTEGER NOT NULL DEFAULT 0 CHECK (size >= 0),
    sha256     BLOB,
    mime       TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (updated_at GLOB '????-??-??T??:??:??.??????Z'),
    version    INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    trashed_at TEXT CHECK (trashed_at GLOB '????-??-??T??:??:??.??????Z'),
    edited_on  BLOB,
    CONSTRAINT nodes_trash_kind CHECK (trashed_at IS NULL OR kind = 'file')
) STRICT;
CREATE INDEX nodes_owner_parent_idx ON nodes (owner_id, parent_id);
CREATE INDEX nodes_owner_sha256_idx ON nodes (owner_id, sha256)
    WHERE trashed_at IS NULL AND kind = 'file' AND sha256 IS NOT NULL;
CREATE UNIQUE INDEX nodes_unique_name ON nodes (owner_id, ifnull(parent_id, x''), kind, name)
    WHERE trashed_at IS NULL;

CREATE TABLE user_folders (
    user_id           BLOB PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    trash_id          BLOB NOT NULL UNIQUE REFERENCES nodes (id),
    lost_and_found_id BLOB NOT NULL UNIQUE REFERENCES nodes (id)
) STRICT;

CREATE TABLE trash_entries (
    node_id       BLOB PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
    original_path TEXT NOT NULL
) STRICT;

CREATE TABLE node_properties (
    node_id       BLOB PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
    source_device TEXT
) STRICT;

CREATE TABLE file_versions (
    id          BLOB PRIMARY KEY,
    node_id     BLOB NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    owner_id    BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    version     INTEGER NOT NULL CHECK (version >= 1),
    size        INTEGER NOT NULL CHECK (size >= 0),
    sha256      BLOB NOT NULL,
    mime        TEXT NOT NULL,
    modified_at TEXT NOT NULL CHECK (modified_at GLOB '????-??-??T??:??:??.??????Z'),
    archived_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (archived_at GLOB '????-??-??T??:??:??.??????Z'),
    edited_on   BLOB,
    CONSTRAINT file_versions_unique UNIQUE (node_id, version)
) STRICT;
CREATE INDEX file_versions_owner_idx ON file_versions (owner_id);
CREATE INDEX file_versions_owner_sha256_idx ON file_versions (owner_id, sha256);

CREATE TABLE search_entries (
    id               INTEGER PRIMARY KEY,
    node_id          BLOB NOT NULL UNIQUE REFERENCES nodes (id) ON DELETE CASCADE,
    owner_id         BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content_provider TEXT,
    content_sha256   BLOB,
    indexed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (indexed_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;
CREATE INDEX search_entries_owner_idx ON search_entries (owner_id);

CREATE VIRTUAL TABLE search_fts USING fts5 (
    name,
    content,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER search_entries_forget AFTER DELETE ON search_entries
BEGIN
    DELETE FROM search_fts WHERE rowid = OLD.id;
END;

CREATE TABLE node_changes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id   BLOB NOT NULL,
    node_id    BLOB NOT NULL,
    changed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (changed_at GLOB '????-??-??T??:??:??.??????Z'),
    device_id  BLOB
) STRICT;
CREATE INDEX node_changes_owner_seq ON node_changes (owner_id, seq);
CREATE INDEX node_changes_changed_at ON node_changes (changed_at);
CREATE INDEX node_changes_owner_node_seq ON node_changes (owner_id, node_id, seq);

CREATE TABLE node_changes_pruned (
    owner_id BLOB PRIMARY KEY,
    through  INTEGER NOT NULL
) STRICT;

CREATE TABLE change_device (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    device_id BLOB
) STRICT;
INSERT INTO change_device (id, device_id) VALUES (1, NULL);

CREATE TRIGGER nodes_record_created AFTER INSERT ON nodes
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (NEW.owner_id, NEW.id, (SELECT device_id FROM change_device));
END;

CREATE TRIGGER nodes_record_deleted AFTER DELETE ON nodes
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (OLD.owner_id, OLD.id, (SELECT device_id FROM change_device));
END;

CREATE TRIGGER nodes_record_updated AFTER UPDATE ON nodes
WHEN OLD.id IS NOT NEW.id OR OLD.owner_id IS NOT NEW.owner_id
    OR OLD.parent_id IS NOT NEW.parent_id OR OLD.kind IS NOT NEW.kind
    OR OLD.name IS NOT NEW.name OR OLD.size IS NOT NEW.size OR OLD.sha256 IS NOT NEW.sha256
    OR OLD.mime IS NOT NEW.mime OR OLD.created_at IS NOT NEW.created_at
    OR OLD.updated_at IS NOT NEW.updated_at OR OLD.version IS NOT NEW.version
    OR OLD.trashed_at IS NOT NEW.trashed_at OR OLD.edited_on IS NOT NEW.edited_on
BEGIN
    INSERT INTO node_changes (owner_id, node_id, device_id)
    VALUES (NEW.owner_id, NEW.id, (SELECT device_id FROM change_device));
END;

CREATE TABLE devices (
    user_id         BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    id              BLOB NOT NULL,
    name            TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    platform        TEXT NOT NULL CHECK (length(platform) BETWEEN 1 AND 32),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    last_seen_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (last_seen_at GLOB '????-??-??T??:??:??.??????Z'),
    visibility      TEXT NOT NULL DEFAULT 'owner'
                    CHECK (visibility IN ('owner', 'hidden', 'everyone', 'users')),
    client_version  TEXT,
    client_requires TEXT NOT NULL DEFAULT '[]' CHECK (json_type(client_requires) = 'array'),
    PRIMARY KEY (user_id, id)
) STRICT;

CREATE TABLE device_viewers (
    owner_id  BLOB NOT NULL,
    device_id BLOB NOT NULL,
    viewer_id BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    PRIMARY KEY (owner_id, device_id, viewer_id),
    FOREIGN KEY (owner_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE,
    CHECK (viewer_id <> owner_id)
) STRICT;
CREATE INDEX device_viewers_viewer_idx ON device_viewers (viewer_id);

CREATE TABLE sessions (
    id                BLOB PRIMARY KEY,
    user_id           BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    device_id         BLOB,
    label             TEXT,
    parent_session_id BLOB REFERENCES sessions (id) ON DELETE CASCADE,
    auth_methods TEXT NOT NULL CHECK (json_type(auth_methods) = 'array'),
    authenticated_at TEXT NOT NULL CHECK (authenticated_at GLOB '????-??-??T??:??:??.??????Z'),
    second_factor_at TEXT CHECK (second_factor_at GLOB '????-??-??T??:??:??.??????Z'),
    FOREIGN KEY (user_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE,
    CONSTRAINT sessions_label_parent_check CHECK ((label IS NULL) = (parent_session_id IS NULL))
) STRICT;
CREATE INDEX sessions_user_idx ON sessions (user_id);
CREATE INDEX sessions_device_idx ON sessions (user_id, device_id);
CREATE UNIQUE INDEX sessions_parent_label_idx ON sessions (parent_session_id, label)
    WHERE parent_session_id IS NOT NULL;

CREATE TABLE refresh_tokens (
    id         BLOB PRIMARY KEY,
    user_id    BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    family_id  BLOB NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    token_hash BLOB NOT NULL UNIQUE,
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    revoked_at TEXT CHECK (revoked_at GLOB '????-??-??T??:??:??.??????Z'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;
CREATE INDEX refresh_tokens_family_idx ON refresh_tokens (family_id);

CREATE TABLE oidc_pending (
    state_hash        BLOB PRIMARY KEY,
    nonce             TEXT NOT NULL,
    idp_pkce_verifier TEXT NOT NULL,
    client_redirect   TEXT NOT NULL,
    client_challenge  TEXT NOT NULL,
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    tenant_id         INTEGER NOT NULL REFERENCES tenants (id) ON DELETE CASCADE
) STRICT;

CREATE TABLE login_codes (
    code_hash        BLOB PRIMARY KEY,
    user_id          BLOB NOT NULL,
    client_challenge TEXT NOT NULL,
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    tenant_id        INTEGER NOT NULL,
    auth_methods TEXT NOT NULL CHECK (json_type(auth_methods) = 'array'),
    authenticated_at TEXT NOT NULL CHECK (authenticated_at GLOB '????-??-??T??:??:??.??????Z'),
    second_factor_at TEXT CHECK (second_factor_at GLOB '????-??-??T??:??:??.??????Z'),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;

CREATE TABLE browser_logins (
    flow_hash        BLOB PRIMARY KEY,
    tenant_id        INTEGER NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    client_redirect  TEXT NOT NULL CHECK (length(client_redirect) <= 128),
    client_challenge TEXT NOT NULL,
    device_name      TEXT CHECK (length(device_name) BETWEEN 1 AND 64),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;
CREATE INDEX browser_logins_tenant_idx ON browser_logins (tenant_id, expires_at);

CREATE TABLE login_attempts (
    tenant_id      INTEGER NOT NULL,
    username       TEXT NOT NULL,
    source         TEXT NOT NULL DEFAULT '',
    failures       INTEGER NOT NULL DEFAULT 0,
    blocked_until TEXT CHECK (blocked_until GLOB '????-??-??T??:??:??.??????Z'),
    last_failed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (last_failed_at GLOB '????-??-??T??:??:??.??????Z'),
    PRIMARY KEY (tenant_id, username, source)
) STRICT;

CREATE TABLE pending_logins (
    token_hash      BLOB PRIMARY KEY,
    tenant_id       INTEGER NOT NULL,
    user_id         BLOB NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    webauthn_state  TEXT CHECK (json_valid(webauthn_state)),
    webauthn_origin TEXT,
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX pending_logins_expiry ON pending_logins (expires_at);

CREATE TABLE user_totp (
    user_id      BLOB PRIMARY KEY,
    tenant_id    INTEGER NOT NULL,
    secret       BLOB NOT NULL,
    last_step    INTEGER NOT NULL DEFAULT 0,
    confirmed_at TEXT CHECK (confirmed_at GLOB '????-??-??T??:??:??.??????Z'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;

CREATE TABLE user_recovery_codes (
    tenant_id INTEGER NOT NULL,
    user_id   BLOB NOT NULL,
    code_hash BLOB NOT NULL,
    used_at TEXT CHECK (used_at GLOB '????-??-??T??:??:??.??????Z'),
    PRIMARY KEY (user_id, code_hash),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;

CREATE TABLE user_webauthn (
    id            BLOB PRIMARY KEY,
    tenant_id     INTEGER NOT NULL,
    user_id       BLOB NOT NULL,
    credential_id BLOB NOT NULL,
    credential    TEXT NOT NULL CHECK (json_valid(credential)),
    kind          TEXT NOT NULL CHECK (kind IN ('passkey', 'security_key')),
    rp_id         TEXT NOT NULL,
    name          TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    last_used_at TEXT CHECK (last_used_at GLOB '????-??-??T??:??:??.??????Z'),
    UNIQUE (tenant_id, credential_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX user_webauthn_user ON user_webauthn (user_id);

CREATE TABLE webauthn_ceremonies (
    id         BLOB PRIMARY KEY,
    tenant_id  INTEGER NOT NULL,
    user_id    BLOB,
    kind       TEXT NOT NULL
               CHECK (kind IN ('add_passkey', 'add_security_key', 'sign_in', 'reauthenticate')),
    origin     TEXT NOT NULL,
    state      TEXT NOT NULL CHECK (json_valid(state)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX webauthn_ceremonies_expiry ON webauthn_ceremonies (expires_at);

CREATE TABLE secrets_key_checks (
    tenant_id  INTEGER PRIMARY KEY REFERENCES tenants (id) ON DELETE CASCADE,
    sealed     BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE TABLE uploads (
    id               BLOB PRIMARY KEY,
    owner_id         BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    parent_id        BLOB,
    node_id          BLOB,
    name             TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 1387 AND instr(name, '/') = 0 AND instr(name, '\') = 0 AND name NOT IN ('.', '..')),
    size             INTEGER NOT NULL CHECK (size >= 0),
    mime             TEXT,
    modified_at TEXT CHECK (modified_at GLOB '????-??-??T??:??:??.??????Z'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (updated_at GLOB '????-??-??T??:??:??.??????Z'),
    device_id        BLOB,
    keep_both INTEGER NOT NULL DEFAULT 0 CHECK (keep_both IN (0, 1)),
    auto_upload INTEGER NOT NULL DEFAULT 0 CHECK (auto_upload IN (0, 1)),
    version_of       BLOB,
    transfer_item_id BLOB REFERENCES transfer_items (id) ON DELETE CASCADE
) STRICT;
CREATE INDEX uploads_owner_idx ON uploads (owner_id);
CREATE INDEX uploads_device_idx ON uploads (owner_id, device_id);
CREATE INDEX uploads_updated_idx ON uploads (updated_at);
CREATE INDEX uploads_transfer_item_idx ON uploads (transfer_item_id);

CREATE TABLE shares (
    id         BLOB PRIMARY KEY,
    owner_id   BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at TEXT CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (updated_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;
CREATE INDEX shares_owner_idx ON shares (owner_id);

CREATE TABLE share_items (
    share_id BLOB NOT NULL REFERENCES shares (id) ON DELETE CASCADE,
    node_id  BLOB NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
    PRIMARY KEY (share_id, node_id)
) STRICT;
CREATE INDEX share_items_node_idx ON share_items (node_id);

CREATE TABLE share_links (
    share_id         BLOB PRIMARY KEY REFERENCES shares (id) ON DELETE CASCADE,
    token            TEXT NOT NULL UNIQUE CHECK (length(token) BETWEEN 32 AND 128),
    password_hash    TEXT,
    password_version INTEGER NOT NULL DEFAULT 0,
    permission       TEXT NOT NULL DEFAULT 'read' CHECK (permission = 'read')
) STRICT;

CREATE TABLE share_users (
    share_id   BLOB NOT NULL REFERENCES shares (id) ON DELETE CASCADE,
    user_id    BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    permission TEXT NOT NULL DEFAULT 'read' CHECK (permission = 'read'),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    PRIMARY KEY (share_id, user_id)
) STRICT;
CREATE INDEX share_users_user_idx ON share_users (user_id);

CREATE TABLE transfers (
    id               BLOB PRIMARY KEY,
    sender_id        BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    sender_device    BLOB,
    recipient_id     BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    recipient_device BLOB NOT NULL,
    state            TEXT NOT NULL DEFAULT 'uploading' CHECK (state IN
                     ('uploading', 'ready', 'declined', 'downloaded', 'saved', 'cancelled')),
    total_bytes      INTEGER NOT NULL CHECK (total_bytes >= 0),
    item_count       INTEGER NOT NULL CHECK (item_count > 0),
    message          TEXT CHECK (length(message) <= 1000),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    ready_at TEXT CHECK (ready_at GLOB '????-??-??T??:??:??.??????Z'),
    expires_at TEXT NOT NULL CHECK (expires_at GLOB '????-??-??T??:??:??.??????Z'),
    finished_at TEXT CHECK (finished_at GLOB '????-??-??T??:??:??.??????Z'),
    FOREIGN KEY (recipient_id, recipient_device) REFERENCES devices (user_id, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX transfers_recipient_idx ON transfers (recipient_id, state);
CREATE INDEX transfers_sender_idx ON transfers (sender_id);
CREATE INDEX transfers_expires_idx ON transfers (expires_at);

CREATE TABLE transfer_items (
    id          BLOB PRIMARY KEY,
    transfer_id BLOB NOT NULL REFERENCES transfers (id) ON DELETE CASCADE,
    path        TEXT NOT NULL CHECK (length(path) BETWEEN 1 AND 4096),
    kind        TEXT NOT NULL CHECK (kind IN ('file', 'folder')),
    size        INTEGER NOT NULL DEFAULT 0 CHECK (size >= 0),
    sha256      BLOB,
    mime        TEXT,
    modified_at TEXT CHECK (modified_at GLOB '????-??-??T??:??:??.??????Z'),
    node_id     BLOB,
    UNIQUE (transfer_id, path)
) STRICT;

CREATE TABLE vaults (
    user_id    BLOB PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    epoch      INTEGER NOT NULL DEFAULT 1 CHECK (epoch >= 1),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z')
) STRICT;

CREATE TABLE vault_unlockers (
    id                BLOB PRIMARY KEY,
    user_id           BLOB NOT NULL REFERENCES vaults (user_id) ON DELETE CASCADE,
    kind              TEXT NOT NULL CHECK (kind IN ('security_key', 'recovery', 'device')),
    name              TEXT CHECK (length(name) BETWEEN 1 AND 64),
    credential_id     BLOB CHECK (length(credential_id) BETWEEN 1 AND 1023),
    rp_id             TEXT CHECK (length(rp_id) BETWEEN 1 AND 253),
    prf_salt          BLOB CHECK (length(prf_salt) = 32),
    wrapped_vault_key BLOB NOT NULL CHECK (length(wrapped_vault_key) = 73),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    UNIQUE (user_id, credential_id),
    CONSTRAINT vault_unlockers_fields CHECK (CASE kind
        WHEN 'security_key' THEN name IS NOT NULL AND credential_id IS NOT NULL
                                 AND rp_id IS NOT NULL AND prf_salt IS NOT NULL
        WHEN 'device' THEN name IS NOT NULL AND credential_id IS NOT NULL
                           AND rp_id IS NULL AND prf_salt IS NOT NULL
        ELSE name IS NULL AND credential_id IS NULL AND rp_id IS NULL AND prf_salt IS NULL
    END)
) STRICT;
CREATE UNIQUE INDEX vault_unlockers_one_recovery ON vault_unlockers (user_id)
    WHERE kind = 'recovery';

CREATE TABLE protected_folders (
    node_id                 BLOB PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
    owner_id                BLOB NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    lock                    TEXT NOT NULL CHECK (lock IN ('security_key', 'password')),
    recipient               TEXT NOT NULL CHECK (length(recipient) = 62
                            AND recipient GLOB 'age1*'
                            AND NOT substr(recipient, 5) GLOB '*[^02-9ac-hj-np-z]*'),
    wrapped_secret          BLOB NOT NULL CHECK (length(wrapped_secret) = 73),
    epoch                   INTEGER,
    recovery_wrapped_secret BLOB CHECK (length(recovery_wrapped_secret) = 73),
    kdf_salt                BLOB CHECK (length(kdf_salt) = 16),
    kdf_memory_kib          INTEGER CHECK (kdf_memory_kib > 0),
    kdf_iterations          INTEGER CHECK (kdf_iterations > 0),
    kdf_parallelism         INTEGER CHECK (kdf_parallelism > 0),
    format                  INTEGER NOT NULL DEFAULT 1,
    state                   TEXT NOT NULL
                            CHECK (state IN ('protecting', 'protected', 'unprotecting')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f000Z')) CHECK (created_at GLOB '????-??-??T??:??:??.??????Z'),
    CHECK ((lock = 'security_key') = (epoch IS NOT NULL)),
    CHECK ((lock = 'password') = (recovery_wrapped_secret IS NOT NULL AND kdf_salt IS NOT NULL
        AND kdf_memory_kib IS NOT NULL AND kdf_iterations IS NOT NULL
        AND kdf_parallelism IS NOT NULL)),
    CHECK (lock = 'password' OR (recovery_wrapped_secret IS NULL AND kdf_salt IS NULL
        AND kdf_memory_kib IS NULL AND kdf_iterations IS NULL AND kdf_parallelism IS NULL))
) STRICT;
CREATE INDEX protected_folders_owner ON protected_folders (owner_id);
