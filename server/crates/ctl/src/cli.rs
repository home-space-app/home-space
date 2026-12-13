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
    /// The SMART health of this host's disks; reading it needs root.
    Disks(DisksArgs),
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct DisksArgs {
    #[command(subcommand)]
    pub command: Option<DisksCommand>,
    #[command(flatten)]
    pub dirs: RoleDirs,
}

#[derive(Subcommand)]
pub enum DisksCommand {
    /// Write a report for the server into OUT; the timer `disks setup` installs runs this as
    /// root.
    Collect {
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
        #[command(flatten)]
        dirs: RoleDirs,
    },
    /// Install a systemd timer that writes a report every 6 hours (Linux, asks for sudo once).
    Setup {
        #[arg(long)]
        dry_run: bool,
    },
}

/// The server's directories, so the disks that hold them are named after what they hold.
#[derive(clap::Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleDirs {
    /// The directory of the stored files.
    #[arg(long, value_name = "PATH")]
    pub data_dir: Option<PathBuf>,
    /// The database's directory.
    #[arg(long, value_name = "PATH")]
    pub db_dir: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum ClusterCommand {
    /// Make this server the primary of a new cluster.
    Init {
        /// What to call this instance, such as "n100".
        #[arg(long)]
        name: String,
        /// This server's address as the other instances reach it, such as http://n100.lan:8080.
        #[arg(long)]
        url: String,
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
    /// On a new, empty server: become a secondary of the primary at PRIMARY_URL.
    Join {
        /// The primary's address as this server reaches it, such as http://n100.lan:8080.
        primary_url: String,
        /// The token `cluster add-secondary` printed on the primary.
        #[arg(long, env = "HOMESPACE_CLUSTER_TOKEN", hide_env_values = true)]
        token: String,
        #[arg(long)]
        name: String,
        /// This server's address as the other instances reach it, such as http://pi.lan:8080.
        #[arg(long)]
        url: String,
    },
    /// Show this instance's role, the other instances and how far they are.
    Status,
    /// On a secondary whose primary is gone: make it the primary. Writes the old primary made
    /// after this secondary's last applied change are not on it.
    Promote {
        #[arg(long)]
        yes: bool,
        /// Promote even though the primary still answers.
        #[arg(long)]
        force: bool,
    },
    /// On a secondary: make it the primary without losing a write. The primary stops taking
    /// writes for a few seconds, this one catches up, and the old primary follows it.
    Switchover {
        /// How long to wait for this secondary to catch up before calling it off.
        #[arg(long, default_value_t = 120)]
        timeout_secs: u64,
    },
    /// On an old primary that was replaced, or a secondary that drifted: copy everything from
    /// the current primary again. An old primary first sends the files it wrote after it was
    /// replaced to their owners' Lost & Found on the new one.
    Rejoin {
        /// The current primary's address; found among the other instances when left out.
        #[arg(long)]
        primary: Option<String>,
        /// A token `cluster add-secondary` printed on the primary; this instance's own when
        /// left out.
        #[arg(long, env = "HOMESPACE_CLUSTER_TOKEN", hide_env_values = true)]
        token: Option<String>,
        #[arg(long, env = "HOMESPACE_STORAGE_ROOT", default_value = "./data")]
        storage_root: PathBuf,
        #[arg(long)]
        yes: bool,
    },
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

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse(args: &[&str]) -> Command {
        Cli::try_parse_from(std::iter::once("homespace-ctl").chain(args.iter().copied()))
            .expect("parses")
            .command
    }

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn disks_collect_takes_the_drop_directory_and_the_role_directories() {
        let Command::Disks(args) = parse(&[
            "disks",
            "collect",
            "--out",
            "/opt/homespace/health",
            "--data-dir",
            "/srv/files",
        ]) else {
            panic!("not the disks command");
        };
        let Some(DisksCommand::Collect { out, dirs }) = args.command else {
            panic!("not disks collect");
        };
        assert_eq!(out, PathBuf::from("/opt/homespace/health"));
        assert_eq!(dirs.data_dir, Some(PathBuf::from("/srv/files")));
        assert_eq!(dirs.db_dir, None);
    }

    #[test]
    fn disks_alone_shows_the_disks_now() {
        let Command::Disks(args) = parse(&["disks", "--db-dir", "/srv/db"]) else {
            panic!("not the disks command");
        };
        assert!(args.command.is_none());
        assert_eq!(args.dirs.db_dir, Some(PathBuf::from("/srv/db")));
    }
}
