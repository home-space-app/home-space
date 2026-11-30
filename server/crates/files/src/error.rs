use db::DbError;
use protocol::{AsProblem, Problem, ProblemType};

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error("the request body was cut off")]
    Interrupted,
    #[error("the body exceeds the maximum size of {limit} bytes")]
    TooLarge { limit: u64 },
}

impl From<BodyError> for FilesError {
    fn from(err: BodyError) -> Self {
        match err {
            BodyError::Interrupted => Self::BodyInterrupted,
            BodyError::TooLarge { limit } => Self::TooLarge { limit },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("not found")]
    NotFound,
    #[error("a node with this name already exists")]
    Conflict,
    #[error("invalid name")]
    InvalidName,
    #[error("{0}")]
    Protected(&'static str),
    #[error("cannot move a folder into itself")]
    Cycle,
    #[error("Lost & Found cannot be deleted")]
    LostAndFound,
    #[error("node is not a file")]
    NotAFile,
    #[error("the request body was cut off")]
    BodyInterrupted,
    #[error("upload exceeds the maximum size of {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("not enough storage: {available} of your {quota} bytes are left")]
    QuotaExceeded { quota: u64, available: u64 },
    #[error("upload has {current} bytes; the chunk must start there")]
    OffsetMismatch { current: u64 },
    #[error("the device cannot receive files from you")]
    Forbidden,
    #[error("the transfer is no longer available")]
    Gone,
    #[error("the transfer is not ready yet")]
    NotReady,
    #[error("{0}")]
    InvalidTransfer(String),
    #[error("these changes are no longer kept; list everything again")]
    ChangesPruned,
    #[error("too many items to download at once; at most {limit} fit")]
    TooManyItems { limit: usize },
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(DbError),
}

impl From<DbError> for FilesError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound => Self::NotFound,
            DbError::Conflict => Self::Conflict,
            DbError::Invalid => Self::InvalidName,
            other => Self::Db(other),
        }
    }
}

impl AsProblem for FilesError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::NotFound => ProblemType::NotFound,
            Self::Conflict => ProblemType::NameTaken,
            Self::InvalidName => ProblemType::InvalidName,
            Self::Cycle => ProblemType::MoveIntoItself,
            Self::Protected(_) => ProblemType::Protected,
            Self::LostAndFound => ProblemType::LostAndFound,
            Self::NotAFile => ProblemType::NotAFile,
            Self::BodyInterrupted => ProblemType::BodyInterrupted,
            Self::TooLarge { .. } => ProblemType::TooLarge,
            Self::QuotaExceeded { .. } => ProblemType::QuotaExceeded,
            Self::OffsetMismatch { .. } => ProblemType::OffsetMismatch,
            Self::Forbidden => ProblemType::Forbidden,
            Self::Gone => ProblemType::TransferGone,
            Self::NotReady => ProblemType::TransferNotReady,
            Self::InvalidTransfer(_) => ProblemType::InvalidTransfer,
            Self::TooManyItems { .. } => ProblemType::TooManyItems,
            Self::ChangesPruned => ProblemType::ChangesPruned,
            Self::Io(_) | Self::Db(_) => ProblemType::Internal,
        }
    }

    fn extend(&self, problem: &mut Problem) {
        match *self {
            Self::TooLarge { limit } => problem.limit = Some(limit),
            Self::TooManyItems { limit } => problem.limit = u64::try_from(limit).ok(),
            Self::QuotaExceeded { quota, available } => {
                problem.quota = Some(quota);
                problem.available = Some(available);
            }
            Self::OffsetMismatch { current } => problem.current_offset = Some(current),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_errors_mean_one_thing_each() {
        assert!(matches!(
            FilesError::from(DbError::NotFound),
            FilesError::NotFound
        ));
        assert!(matches!(
            FilesError::from(DbError::Conflict),
            FilesError::Conflict
        ));
        assert_eq!(
            FilesError::ChangesPruned.problem_type(),
            ProblemType::ChangesPruned
        );
        assert_eq!(
            FilesError::from(DbError::Sqlx(sqlx::Error::PoolTimedOut)).problem_type(),
            ProblemType::Internal
        );
    }
}
