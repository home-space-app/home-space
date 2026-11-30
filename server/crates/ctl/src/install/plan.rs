use std::path::PathBuf;

use crate::installation::Engine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Runtime {
    pub engine: Engine,
    pub rootless: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretStore {
    EnvFile,
    Files,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceUser {
    Existing(Owner),
    Create { name: String },
}

impl ServiceUser {
    pub fn name(&self) -> &str {
        match self {
            Self::Existing(owner) => &owner.name,
            Self::Create { name } => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Storage {
    Volumes,
    HostDirs {
        db: PathBuf,
        files: PathBuf,
        user: ServiceUser,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    pub value: String,
    pub generated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Database {
    Postgres { user: String, password: Secret },
    Sqlite,
}

impl Database {
    pub fn password(&self) -> Option<&Secret> {
        match self {
            Self::Postgres { password, .. } => Some(password),
            Self::Sqlite => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Oidc {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    Passwords,
    Oidc(Oidc),
    OidcAndPasswords(Oidc),
}

impl Auth {
    pub fn oidc(&self) -> Option<&Oidc> {
        match self {
            Self::Passwords => None,
            Self::Oidc(oidc) | Self::OidcAndPasswords(oidc) => Some(oidc),
        }
    }

    pub fn password_login(&self) -> bool {
        !matches!(self, Self::Oidc(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proxy {
    None,
    Nginx { server_name: String },
    Other,
}

impl Proxy {
    pub fn trusts_forwarded_for(&self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub runtime: Runtime,
    pub dir: PathBuf,
    pub project: String,
    pub secrets: SecretStore,
    pub storage: Storage,
    pub database: Database,
    pub jwt_secret: Secret,
    pub secrets_key: Secret,
    pub proxy: Proxy,
    pub public_url: String,
    pub auth: Auth,
    pub port: u16,
    pub listen: String,
}

impl InstallPlan {
    pub fn keep_id(&self) -> bool {
        self.runtime.engine == Engine::Podman
            && self.runtime.rootless
            && matches!(self.storage, Storage::HostDirs { .. })
    }
}

pub mod defaults {
    pub const DIR: &str = "/opt/homespace";
    pub const PROJECT: &str = "homespace";
    pub const PROJECT_VAR: &str = "HOMESPACE_COMPOSE_PROJECT";
    pub const DB_DIR: &str = "/srv/homespace/db";
    pub const FILES_DIR: &str = "/srv/homespace/files";
    pub const SERVICE_USER: &str = "homespace";
    pub const DB_USER: &str = "homespace";
    pub const OIDC_NAME: &str = "Single sign-on";
    pub const MAX_UPLOAD_BYTES: u64 = 10_737_418_240;
    pub const ACCESS_TTL_SECS: u64 = 900;
    pub const REFRESH_TTL_SECS: u64 = 2_592_000;
    pub const DB_IMAGE: &str = "docker.io/library/postgres:18";
    pub const SQLITE_DIR: &str = "/db";
    pub const SQLITE_URL: &str = "sqlite:///db/homespace.db";
    pub const APP_IMAGE: &str = concat!(
        "docker.io/homespaceapp/home-space:",
        env!("CARGO_PKG_VERSION")
    );
}
