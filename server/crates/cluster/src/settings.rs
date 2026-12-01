//! The configuration every instance of a cluster must share: the same secrets key, JWT secret,
//! OIDC settings and public URL per tenant. Sessions and sealed secrets replicate, so a secondary
//! with other keys would sign everyone out, or fail to open authenticator apps, once promoted.
//! The primary sends fingerprints of its settings when a secondary signs in; the secondary
//! compares them with its own and loads nothing while they differ.

use std::{future::Future, pin::Pin, sync::Arc};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use db::TenantId;

/// What an instance says about its shared configuration. Secrets only as fingerprints.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedConfig {
    /// `single` or `host`; empty when the instance does not say.
    pub tenant_mode: String,
    pub tenants: Vec<TenantChecks>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantChecks {
    pub tenant: i32,
    /// Why this tenant's settings are invalid on the instance; the rest is then empty.
    pub error: Option<String>,
    pub secrets_key: Option<String>,
    pub jwt_secret: Option<String>,
    pub oidc: Option<String>,
    pub public_url: Option<String>,
}

/// One tenant's settings, as the server read them.
#[derive(Clone, Debug, Default)]
pub struct TenantSecrets<'a> {
    pub secrets_key: Option<&'a str>,
    pub jwt_secret: &'a [u8],
    /// Every OIDC setting that changes who may sign in, in a fixed order.
    pub oidc: Option<Vec<&'a str>>,
    pub public_url: Option<&'a str>,
}

impl TenantChecks {
    pub fn new(tenant: TenantId, secrets: &TenantSecrets<'_>) -> Self {
        let fingerprint = |name: &str, value: &[u8]| fingerprint(tenant, name, value);
        Self {
            tenant: tenant.0,
            error: None,
            secrets_key: secrets
                .secrets_key
                .map(|key| fingerprint("secrets-key", key.as_bytes())),
            jwt_secret: Some(fingerprint("jwt-secret", secrets.jwt_secret)),
            oidc: secrets
                .oidc
                .as_ref()
                .map(|parts| fingerprint("oidc", parts.join("\n").as_bytes())),
            public_url: secrets.public_url.map(str::to_owned),
        }
    }

    pub fn invalid(tenant: TenantId, error: String) -> Self {
        Self {
            tenant: tenant.0,
            error: Some(error),
            ..Self::default()
        }
    }
}

fn fingerprint(tenant: TenantId, name: &str, value: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"homespace-cluster-check\0");
    hash.update(tenant.0.to_be_bytes());
    hash.update(name.as_bytes());
    hash.update(b"\0");
    hash.update(value);
    hex(&hash.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub type SettingsFuture<'a> = Pin<Box<dyn Future<Output = SharedConfig> + Send + 'a>>;

/// Reads the shared configuration of the given tenants.
pub trait Settings: Send + Sync + std::fmt::Debug {
    fn shared(&self, tenants: Vec<TenantId>) -> SettingsFuture<'_>;
}

pub type SharedSettings = Arc<dyn Settings>;

/// For tests and tools: says nothing, so nothing is compared.
#[derive(Debug)]
pub struct Unchecked;

impl Settings for Unchecked {
    fn shared(&self, _: Vec<TenantId>) -> SettingsFuture<'_> {
        Box::pin(async { SharedConfig::default() })
    }
}

/// Fixed settings, for tests.
#[derive(Debug)]
pub struct Fixed(pub SharedConfig);

impl Settings for Fixed {
    fn shared(&self, tenants: Vec<TenantId>) -> SettingsFuture<'_> {
        let mut config = self.0.clone();
        config
            .tenants
            .retain(|checks| tenants.contains(&TenantId(checks.tenant)));
        Box::pin(async move { config })
    }
}

/// How this instance's configuration differs from the primary's, one sentence each.
pub fn differences(primary: &SharedConfig, own: &SharedConfig) -> Vec<String> {
    let mut found = Vec::new();
    if !primary.tenant_mode.is_empty() && primary.tenant_mode != own.tenant_mode {
        found.push(format!(
            "HOMESPACE_TENANT_MODE is {:?} here and {:?} on the primary",
            own.tenant_mode, primary.tenant_mode
        ));
    }
    for theirs in &primary.tenants {
        if theirs.error.is_some() {
            continue;
        }
        let tenant = TenantId(theirs.tenant);
        let Some(ours) = own.tenants.iter().find(|ours| ours.tenant == theirs.tenant) else {
            found.push(format!("tenant {tenant} has no settings here"));
            continue;
        };
        if let Some(error) = &ours.error {
            found.push(format!("tenant {tenant}: {error}"));
            continue;
        }
        let var = |name: &str| var(tenant, name);
        if ours.secrets_key != theirs.secrets_key {
            found.push(format!(
                "{} differs from the primary's",
                var("HOMESPACE_SECRETS_KEY")
            ));
        }
        if ours.jwt_secret != theirs.jwt_secret {
            found.push(format!(
                "{} differs from the primary's",
                var("HOMESPACE_JWT_SECRET")
            ));
        }
        if ours.oidc != theirs.oidc {
            found.push(format!(
                "the single sign-on settings ({}…) differ from the primary's",
                var("HOMESPACE_OIDC_")
            ));
        }
        if ours.public_url != theirs.public_url {
            found.push(format!(
                "{} is {} here and {} on the primary",
                var("HOMESPACE_PUBLIC_URL"),
                shown(ours.public_url.as_deref()),
                shown(theirs.public_url.as_deref())
            ));
        }
    }
    found
}

fn var(tenant: TenantId, name: &str) -> String {
    if tenant == TenantId::DEFAULT {
        name.to_owned()
    } else if let Some(prefix) = name.strip_suffix('_') {
        format!("{prefix}_*_{tenant}")
    } else {
        format!("{name}_{tenant}")
    }
}

fn shown(url: Option<&str>) -> String {
    url.map_or_else(|| "not set".to_owned(), |url| format!("{url:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JWT: &[u8] = b"jwt-value";

    fn tenant(id: i32, secrets: &TenantSecrets<'_>) -> TenantChecks {
        TenantChecks::new(TenantId(id), secrets)
    }

    fn config(tenants: Vec<TenantChecks>) -> SharedConfig {
        SharedConfig {
            tenant_mode: "host".to_owned(),
            tenants,
        }
    }

    fn base() -> TenantSecrets<'static> {
        TenantSecrets {
            secrets_key: Some("k3y-value"),
            jwt_secret: JWT,
            oidc: Some(vec!["https://idp", "homespace", "0idc-value"]),
            public_url: Some("https://files.lan"),
        }
    }

    #[test]
    fn the_same_settings_match() {
        let primary = config(vec![tenant(1, &base()), tenant(2, &base())]);
        assert_eq!(
            differences(&primary, &primary.clone()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn no_secret_is_sent_in_the_clear() {
        let checks = tenant(1, &base());
        let wire = serde_json::to_string(&checks).expect("json");
        for secret in ["k3y-value", "jwt-value", "0idc-value"] {
            assert!(!wire.contains(secret), "{wire}");
        }
        assert_ne!(
            tenant(1, &base()).jwt_secret,
            tenant(2, &base()).jwt_secret,
            "a fingerprint depends on the tenant"
        );
    }

    #[test]
    fn each_difference_is_named() {
        let primary = config(vec![tenant(1, &base()), tenant(2, &base())]);
        let other = TenantSecrets {
            secrets_key: None,
            jwt_secret: b"other",
            oidc: Some(vec!["https://idp", "homespace", "changed"]),
            public_url: Some("https://pi.lan"),
        };
        let own = SharedConfig {
            tenant_mode: "single".to_owned(),
            tenants: vec![tenant(1, &base()), tenant(2, &other)],
        };
        assert_eq!(
            differences(&primary, &own),
            vec![
                "HOMESPACE_TENANT_MODE is \"single\" here and \"host\" on the primary".to_owned(),
                "HOMESPACE_SECRETS_KEY_2 differs from the primary's".to_owned(),
                "HOMESPACE_JWT_SECRET_2 differs from the primary's".to_owned(),
                "the single sign-on settings (HOMESPACE_OIDC_*_2…) differ from the primary's"
                    .to_owned(),
                "HOMESPACE_PUBLIC_URL_2 is \"https://pi.lan\" here and \"https://files.lan\" on \
                 the primary"
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn a_tenant_invalid_here_is_named_and_one_invalid_on_the_primary_is_skipped() {
        let primary = config(vec![
            tenant(1, &base()),
            TenantChecks::invalid(TenantId(3), "broken".to_owned()),
        ]);
        let own = config(vec![TenantChecks::invalid(
            TenantId(1),
            "HOMESPACE_JWT_SECRET or HOMESPACE_JWT_SECRET_FILE must be set".to_owned(),
        )]);
        assert_eq!(
            differences(&primary, &own),
            vec!["tenant 1: HOMESPACE_JWT_SECRET or HOMESPACE_JWT_SECRET_FILE must be set"]
        );
    }

    #[test]
    fn a_primary_that_says_nothing_is_not_compared() {
        let own = config(vec![tenant(1, &base())]);
        assert!(differences(&SharedConfig::default(), &own).is_empty());
    }
}
