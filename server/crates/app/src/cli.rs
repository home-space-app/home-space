use clap::Parser;

use crate::config::Config;

#[derive(Parser)]
#[command(name = "homespace", about = "Personal file storage server", version)]
pub struct Cli {
    #[command(flatten)]
    pub config: Config,
}
