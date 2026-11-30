use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "homespace-ctl", about = "Manage a Home Space server", version)]
pub struct Cli {
    #[arg(long, global = true, value_name = "PATH")]
    pub env_file: Option<PathBuf>,

    #[arg(long, env = "DATABASE_URL", hide_env_values = true, global = true)]
    pub database_url: Option<String>,

    #[arg(
        long,
        env = "HOMESPACE_DB_PASSWORD",
        hide_env_values = true,
        global = true
    )]
    pub db_password: Option<String>,

    #[arg(long, env = "HOMESPACE_DB_PASSWORD_FILE", global = true)]
    pub db_password_file: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    Install(InstallArgs),
    #[command(subcommand)]
    User(UserCommand),
    #[command(subcommand)]
    Search(SearchCommand),
    #[command(subcommand)]
    Secrets(SecretsCommand),
}

#[derive(clap::Args)]
pub struct InstallArgs {
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Subcommand)]
pub enum SearchCommand {
    Reindex {
        #[arg(long)]
        all: bool,
        #[arg(long, env = "HOMESPACE_STORAGE_ROOT", default_value = "./data")]
        storage_root: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum SecretsCommand {
    Rotate {
        #[arg(long)]
        yes: bool,
        #[command(flatten)]
        tenant: TenantArg,
    },
    #[command(hide = true)]
    Reseal {
        #[command(flatten)]
        tenant: TenantArg,
    },
}

#[derive(Subcommand)]
pub enum UserCommand {
    Add {
        username: String,
        #[arg(long)]
        admin: bool,
        #[arg(long)]
        password_stdin: bool,
        #[command(flatten)]
        tenant: TenantArg,
    },
    List {
        #[command(flatten)]
        tenant: TenantArg,
    },
    Admin {
        username: String,
        #[arg(long)]
        revoke: bool,
        #[command(flatten)]
        tenant: TenantArg,
    },
    Passwd {
        username: String,
        #[arg(long)]
        password_stdin: bool,
        #[command(flatten)]
        tenant: TenantArg,
    },
    #[command(name = "reset-2fa")]
    Reset2fa {
        username: String,
        #[command(flatten)]
        tenant: TenantArg,
    },
}

#[derive(clap::Args)]
pub struct TenantArg {
    #[arg(long)]
    pub tenant: Option<String>,
}
