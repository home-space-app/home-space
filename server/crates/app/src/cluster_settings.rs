//! The configuration the instances of a cluster compare when a secondary signs in.

use anyhow::Result;

use api::TenantMode;
use cluster::{Settings, SettingsFuture, SharedConfig, TenantChecks, TenantSecrets};
use db::TenantId;

use crate::{
    config::{Config, TenantSettings},
    tenants::{EnvSecrets, tenant_settings},
};

#[derive(Debug)]
pub struct ConfigSettings {
    default: TenantSettings,
    mode: TenantMode,
}

impl ConfigSettings {
    pub fn new(config: &Config) -> Self {
        Self {
            default: config.tenant_settings(),
            mode: config.tenant_mode,
        }
    }

    async fn settings(&self, tenant: TenantId) -> Result<TenantSettings> {
        if tenant == TenantId::DEFAULT {
            Ok(self.default.clone())
        } else {
            tenant_settings(&EnvSecrets, tenant).await
        }
    }

    async fn checks(&self, tenant: TenantId) -> Result<TenantChecks> {
        let settings = self.settings(tenant).await?;
        let config = settings.validate()?;
        let secrets_key = settings.secrets_key_value()?;
        let oidc = config.oidc.as_ref().map(|oidc| {
            vec![
                oidc.issuer.as_str(),
                oidc.client_id.as_str(),
                oidc.client_secret.as_deref().unwrap_or_default(),
                oidc.required_group.as_deref().unwrap_or_default(),
                oidc.groups_claim.as_str(),
            ]
        });
        Ok(TenantChecks::new(
            tenant,
            &TenantSecrets {
                secrets_key: secrets_key.as_deref(),
                jwt_secret: &config.jwt_secret,
                oidc,
                public_url: config.public_url.as_deref(),
            },
        ))
    }
}

impl Settings for ConfigSettings {
    fn shared(&self, tenants: Vec<TenantId>) -> SettingsFuture<'_> {
        Box::pin(async move {
            let mut checks = Vec::with_capacity(tenants.len());
            for tenant in tenants {
                checks.push(
                    self.checks(tenant)
                        .await
                        .unwrap_or_else(|err| TenantChecks::invalid(tenant, format!("{err:#}"))),
                );
            }
            SharedConfig {
                tenant_mode: self.mode.to_string(),
                tenants: checks,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use cluster::differences;

    use super::*;

    const JWT: &str = "Xw7pR2nLq9TzVb4KsYc1MdHg6JfAe3Uo8NiZ5tQrWmEx";
    const KEY: &str = "kq3ZcV0m8Tn1yWfLr7uGxP2aHs9EoJd4BbNiC6tM5QzK";

    fn instance(jwt: &str) -> ConfigSettings {
        ConfigSettings {
            default: TenantSettings {
                jwt_secret: Some(jwt.to_owned()),
                secrets_key: Some(KEY.to_owned()),
                public_url: Some("https://files.lan".to_owned()),
                password_login: true,
                ..TenantSettings::default()
            },
            mode: TenantMode::Single,
        }
    }

    #[tokio::test]
    async fn instances_with_the_same_settings_match_and_others_do_not() {
        let primary = instance(JWT).shared(vec![TenantId::DEFAULT]).await;
        assert!(primary.tenants[0].error.is_none(), "{primary:?}");
        let same = instance(JWT).shared(vec![TenantId::DEFAULT]).await;
        assert!(differences(&primary, &same).is_empty());
        let other = instance(&JWT.replace('X', "Y"))
            .shared(vec![TenantId::DEFAULT])
            .await;
        assert_eq!(
            differences(&primary, &other),
            vec!["HOMESPACE_JWT_SECRET differs from the primary's"]
        );
    }

    #[tokio::test]
    async fn invalid_settings_are_reported_as_such() {
        let broken = ConfigSettings {
            default: TenantSettings::default(),
            mode: TenantMode::Single,
        };
        let shared = broken.shared(vec![TenantId::DEFAULT]).await;
        let error = shared.tenants[0].error.as_deref().expect("an error");
        assert!(error.contains("HOMESPACE_JWT_SECRET"), "{error}");
    }
}
