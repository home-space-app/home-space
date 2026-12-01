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
    /// Primary and secondary instances that keep the same data.
    #[command(subcommand)]
    Cluster(ClusterCommand),
}

#[derive(Subcommand)]
pub enum ClusterCommand {
    /// Make this server the primary of a new cluster.
    Init {
        /// What to call this instance, such as "n100".
        #[arg(long)]
        name: String,
    },
    /// On the primary: register a secondary and print the token it joins with.
    AddSecondary {
        #[arg(long)]
        name: String,
    },
    /// On the primary: forget a secondary; its token stops working.
    RemoveSecondary {
        #[arg(long)]
        name: String,
    },
    /// On a new, empty server: become a secondary of the primary at URL.
    Join {
        /// The primary's address as this server reaches it, such as https://n100.lan:8080.
        url: String,
        /// The token `cluster add-secondary` printed on the primary.
        #[arg(long, env = "HOMESPACE_CLUSTER_TOKEN", hide_env_values = true)]
        token: String,
        #[arg(long)]
        name: String,
    },
    /// Show this instance's role and how far the secondaries are.
    Status,
    /// Make this instance standalone again. Its data stays; it stops capturing or following.
    Leave {
        #[arg(long)]
        yes: bool,
    },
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
