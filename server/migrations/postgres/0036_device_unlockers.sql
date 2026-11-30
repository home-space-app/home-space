-- A phone can open the vault with a key in its secure hardware, which answers only after the
-- phone checked the user's fingerprint or face: a 'device' unlocker. It has a name, a credential
-- id (the key's name on the phone) and a PRF salt like a security key, but no RP id.

DO $$
DECLARE
    found record;
BEGIN
    FOR found IN
        SELECT conname FROM pg_constraint
        WHERE conrelid = 'vault_unlockers'::regclass AND contype = 'c'
          AND pg_get_constraintdef(oid) LIKE '%kind%'
    LOOP
        EXECUTE format('ALTER TABLE vault_unlockers DROP CONSTRAINT %I', found.conname);
    END LOOP;
END $$;

ALTER TABLE vault_unlockers
    ADD CONSTRAINT vault_unlockers_kind
        CHECK (kind IN ('security_key', 'recovery', 'device')),
    ADD CONSTRAINT vault_unlockers_fields CHECK (
        CASE kind
            WHEN 'security_key' THEN name IS NOT NULL AND credential_id IS NOT NULL
                                     AND rp_id IS NOT NULL AND prf_salt IS NOT NULL
            WHEN 'device' THEN name IS NOT NULL AND credential_id IS NOT NULL
                               AND rp_id IS NULL AND prf_salt IS NOT NULL
            ELSE name IS NULL AND credential_id IS NULL AND rp_id IS NULL AND prf_salt IS NULL
        END
    );
