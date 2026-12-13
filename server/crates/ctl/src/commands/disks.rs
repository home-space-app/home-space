//! `homespace-ctl disks`: reads the host's disks with smartctl, for the operator now and for the
//! server through the report a systemd timer writes. Runs on the host, never in the container.

mod collect;
mod devices;
mod locate;
mod prerequisites;
mod setup;
mod show;
mod smartctl;
mod units;

use anyhow::Result;

use protocol::DiskRole;

use crate::{
    cli::{DisksArgs, DisksCommand},
    install::system,
};

pub fn run(args: DisksArgs) -> Result<()> {
    match args.command {
        None => show::run(&args.dirs),
        Some(DisksCommand::Collect { out, dirs }) => collect::run(&out, &dirs),
        Some(DisksCommand::Setup { dry_run }) => setup::run(dry_run),
    }
}

fn require_root() -> Result<()> {
    if system::is_root() {
        return Ok(());
    }
    let command_line: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    anyhow::bail!(
        "reading SMART data needs root; run it with sudo: sudo {}",
        command_line.join(" ")
    )
}

fn role_name(role: DiskRole) -> &'static str {
    match role {
        DiskRole::Data => "data",
        DiskRole::Database => "database",
        DiskRole::System => "system",
    }
}
