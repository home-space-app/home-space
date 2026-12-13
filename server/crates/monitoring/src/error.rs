use protocol::{AsProblem, ProblemType};

use db::DbError;
use disk_health::ReportError;

#[derive(Debug, thiserror::Error)]
pub enum MonitorError {
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Report(#[from] ReportError),
    #[error("the stored smartctl report is unreadable: {0}")]
    StoredReport(serde_json::Error),
    #[error("reading the disk health report: {0}")]
    Io(#[from] std::io::Error),
}

impl AsProblem for MonitorError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::NotFound => ProblemType::NotFound,
            Self::Db(_) | Self::Report(_) | Self::StoredReport(_) | Self::Io(_) => {
                ProblemType::Internal
            }
        }
    }
}
