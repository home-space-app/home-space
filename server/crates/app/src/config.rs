use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};

mod checks;
mod tenant;

use checks::non_empty;
pub use tenant::{TenantConfig, TenantSettings};

pub const DEFAULT_OIDC_SCOPES: &str = "openid profile email";
pub const DEFAULT_OIDC_GROUPS_CLAIM: &str = "groups";
pub const DEFAULT_OIDC_NAME: &str = "Single sign-on";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum StorageBackend {
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AlertWebhookFormat {
    Json,
    Ntfy,
}

#[derive(Args, Debug)]
pub struct Config {
    #[arg(long, env = "DATABASE_URL")]
    pub database_url: String,

    #[arg(long, env = "HOMESPACE_DB_PASSWORD", hide_env_values = true)]
    pub db_password: Option<String>,

    #[arg(long, env = "HOMESPACE_DB_PASSWORD_FILE")]
    pub db_password_file: Option<PathBuf>,

    #[arg(long, env = "HOMESPACE_JWT_SECRET", hide_env_values = true)]
    pub jwt_secret: Option<String>,

    #[arg(long, env = "HOMESPACE_JWT_SECRET_FILE")]
    pub jwt_secret_file: Option<PathBuf>,

    #[arg(
        long,
        env = "HOMESPACE_JWT_SECRET_PREVIOUS",
        hide_env_values = true,
        hide = true
    )]
    pub jwt_secret_previous: Option<String>,

    #[arg(long, env = "HOMESPACE_SECRETS_KEY", hide_env_values = true)]
    pub secrets_key: Option<String>,

    #[arg(long, env = "HOMESPACE_SECRETS_KEY_FILE")]
    pub secrets_key_file: Option<PathBuf>,

    #[arg(
        long,
        env = "HOMESPACE_SECRETS_KEY_PREVIOUS",
        hide_env_values = true,
        hide = true
    )]
    pub secrets_key_previous: Option<String>,

    #[arg(long, env = "HOMESPACE_STORAGE", value_enum, default_value_t = StorageBackend::Local)]
    pub storage: StorageBackend,

    #[arg(long, env = "HOMESPACE_STORAGE_ROOT", default_value = "./data")]
    pub storage_root: PathBuf,

    #[arg(long, env = "HOMESPACE_BIND", default_value = "127.0.0.1:8080")]
    pub bind: SocketAddr,

    #[arg(long, env = "HOMESPACE_PORT")]
    pub port: Option<u16>,

    #[arg(
        long,
        env = "HOMESPACE_TRUST_FORWARDED_FOR",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    pub trust_forwarded_for: bool,

    #[arg(long, env = "HOMESPACE_WEB_ROOT")]
    pub web_root: Option<PathBuf>,

    #[arg(long, env = "HOMESPACE_MAX_UPLOAD_BYTES", default_value_t = 10 * 1024 * 1024 * 1024)]
    pub max_upload_bytes: u64,

    #[arg(long, env = "HOMESPACE_UPLOAD_CHUNK_BYTES", default_value_t = files::DEFAULT_CHUNK_BYTES)]
    pub upload_chunk_bytes: u64,

    #[arg(long, env = "HOMESPACE_UPLOAD_EXPIRY_HOURS", default_value_t = 24)]
    pub upload_expiry_hours: u64,

    #[arg(
        long,
        env = "HOMESPACE_USER_DELETION_DELAY_MINUTES",
        default_value_t = 10
    )]
    pub user_deletion_delay_minutes: u64,

    #[arg(long, env = "HOMESPACE_TRANSFER_TTL_HOURS", default_value_t = 24)]
    pub transfer_ttl_hours: u64,

    #[arg(long, env = "HOMESPACE_MAX_TRANSFER_BYTES")]
    pub max_transfer_bytes: Option<u64>,

    #[arg(long, env = "HOMESPACE_ACCESS_TTL_SECS", default_value_t = 900)]
    pub access_ttl_secs: i64,

    #[arg(long, env = "HOMESPACE_REFRESH_TTL_SECS", default_value_t = 30 * 24 * 3600)]
    pub refresh_ttl_secs: i64,

    #[arg(long, env = "HOMESPACE_PUBLIC_URL")]
    pub public_url: Option<String>,

    #[arg(long, env = "HOMESPACE_OIDC_ISSUER")]
    pub oidc_issuer: Option<String>,

    #[arg(long, env = "HOMESPACE_OIDC_CLIENT_ID")]
    pub oidc_client_id: Option<String>,

    #[arg(long, env = "HOMESPACE_OIDC_CLIENT_SECRET", hide_env_values = true)]
    pub oidc_client_secret: Option<String>,

    #[arg(long, env = "HOMESPACE_OIDC_CLIENT_SECRET_FILE")]
    pub oidc_client_secret_file: Option<PathBuf>,

    #[arg(
        long,
        env = "HOMESPACE_OIDC_SCOPES",
        default_value = DEFAULT_OIDC_SCOPES
    )]
    pub oidc_scopes: String,

    #[arg(long, env = "HOMESPACE_OIDC_REQUIRED_GROUP")]
    pub oidc_required_group: Option<String>,

    #[arg(long, env = "HOMESPACE_OIDC_GROUPS_CLAIM", default_value = DEFAULT_OIDC_GROUPS_CLAIM)]
    pub oidc_groups_claim: String,

    #[arg(long, env = "HOMESPACE_OIDC_NAME", default_value = DEFAULT_OIDC_NAME)]
    pub oidc_name: String,

    #[arg(
        long,
        env = "HOMESPACE_PASSWORD_LOGIN",
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    pub password_login: bool,

    #[arg(long, env = "HOMESPACE_TENANT_MODE", default_value = "single")]
    pub tenant_mode: api::TenantMode,

    #[arg(long, env = "HOMESPACE_CHANGES_RETENTION_DAYS")]
    pub changes_retention_days: Option<i64>,

    #[arg(long, env = "HOMESPACE_DISK_HEALTH_DIR", default_value = monitoring::DEFAULT_DROP_DIR)]
    pub disk_health_dir: PathBuf,

    #[arg(long, env = "HOMESPACE_ALERT_WEBHOOK_URL", hide_env_values = true)]
    pub alert_webhook_url: Option<String>,

    #[arg(long, env = "HOMESPACE_ALERT_WEBHOOK_URL_FILE")]
    pub alert_webhook_url_file: Option<PathBuf>,

    #[arg(
        long,
        env = "HOMESPACE_ALERT_WEBHOOK_FORMAT",
        value_enum,
        default_value_t = AlertWebhookFormat::Json
    )]
    pub alert_webhook_format: AlertWebhookFormat,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.transfer_ttl_hours > 0,
            "HOMESPACE_TRANSFER_TTL_HOURS must be at least 1"
        );
        self.tenant_settings()
            .validate()
            .map(drop)
            .context("invalid configuration")
    }

    pub fn tenant_settings(&self) -> TenantSettings {
        TenantSettings {
            suffix: String::new(),
            jwt_secret: self.jwt_secret.clone(),
            jwt_secret_file: self.jwt_secret_file.clone(),
            jwt_secret_previous: self.jwt_secret_previous.clone(),
            secrets_key: self.secrets_key.clone(),
            secrets_key_file: self.secrets_key_file.clone(),
            secrets_key_previous: self.secrets_key_previous.clone(),
            public_url: self.public_url.clone(),
            oidc_issuer: self.oidc_issuer.clone(),
            oidc_client_id: self.oidc_client_id.clone(),
            oidc_client_secret: self.oidc_client_secret.clone(),
            oidc_client_secret_file: self.oidc_client_secret_file.clone(),
            oidc_scopes: self.oidc_scopes.clone(),
            oidc_required_group: self.oidc_required_group.clone(),
            oidc_groups_claim: self.oidc_groups_claim.clone(),
            oidc_name: self.oidc_name.clone(),
            password_login: self.password_login,
        }
    }

    pub fn db_password(&self) -> Result<Option<String>> {
        Ok(auth::secrets::value_or_file(
            "HOMESPACE_DB_PASSWORD",
            self.db_password.as_deref(),
            "HOMESPACE_DB_PASSWORD_FILE",
            self.db_password_file.as_deref(),
        )?)
    }

    pub fn monitor(&self) -> Result<monitoring::MonitorConfig> {
        let url = auth::secrets::value_or_file(
            "HOMESPACE_ALERT_WEBHOOK_URL",
            self.alert_webhook_url.as_deref(),
            "HOMESPACE_ALERT_WEBHOOK_URL_FILE",
            self.alert_webhook_url_file.as_deref(),
        )?;
        let format = match self.alert_webhook_format {
            AlertWebhookFormat::Json => monitoring::WebhookFormat::Json,
            AlertWebhookFormat::Ntfy => monitoring::WebhookFormat::Ntfy,
        };
        Ok(monitoring::MonitorConfig {
            drop_dir: self.disk_health_dir.clone(),
            webhook: url.map(|url| monitoring::WebhookConfig { url, format }),
        })
    }

    pub fn oidc(&self) -> Result<Option<auth::OidcConfig>> {
        self.tenant_settings().oidc()
    }

    pub fn jwt_secret(&self) -> Result<Vec<u8>> {
        self.tenant_settings().jwt_secret()
    }

    pub fn summary(&self) -> Result<protocol::ServerConfig> {
        let oidc = self.oidc()?.map(|oidc| protocol::OidcStatus {
            name: oidc.display_name,
            issuer: oidc.issuer,
            required_group: oidc.required_group,
        });
        Ok(protocol::ServerConfig {
            max_upload_bytes: self.max_upload_bytes,
            upload_chunk_bytes: self.upload_chunk_bytes,
            upload_expiry_hours: self.upload_expiry_hours,
            transfer_ttl_hours: self.transfer_ttl_hours,
            max_transfer_bytes: self.max_transfer_bytes,
            changes_retention_days: self.changes_retention_days,
            user_deletion_delay_minutes: self.user_deletion_delay_minutes,
            password_login: self.password_login,
            oidc,
            access_ttl_secs: self.access_ttl_secs,
            refresh_ttl_secs: self.refresh_ttl_secs,
            secrets_key: self.tenant_settings().secrets_key()?.is_some(),
            public_url: non_empty(&self.public_url).map(str::to_owned),
            bind: self.bind.to_string(),
            published_port: self.port,
            storage: match self.storage {
                StorageBackend::Local => protocol::StorageBackend::Local,
            },
        })
    }
}
