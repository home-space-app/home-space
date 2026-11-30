use tokio::task;

use db::DbError;
use protocol::{AsProblem, ProblemType};

use crate::provider::ExtractError;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("reading content failed: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Extract(#[from] ExtractError),
    #[error("content extraction task failed: {0}")]
    Task(#[from] task::JoinError),
}

impl AsProblem for SearchError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::Db(_) | Self::Io(_) | Self::Extract(_) | Self::Task(_) => ProblemType::Internal,
        }
    }
}
