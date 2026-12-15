use auth::AuthError;
use db::DbError;
use files::FilesError;
use protocol::{AsProblem, FieldError, Problem, ProblemType};

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("not found")]
    NotFound,
    #[error("authentication required")]
    Unauthorized,
    #[error("not allowed")]
    Forbidden,
    #[error("administrators cannot disable, delete or demote themselves")]
    NotYourself { field: &'static str },
    #[error("the account is marked for deletion; cancel the deletion to enable it")]
    MarkedForDeletion,
    #[error("a group with this name already exists")]
    GroupNameTaken,
    #[error("unknown user or group, or the device's owner")]
    InvalidViewer,
    #[error("{message}")]
    Invalid {
        field: &'static str,
        message: &'static str,
    },
    #[error(
        "This is the last key that unlocks your protected folders. Add another key or a recovery key first."
    )]
    LastUnlocker,
    #[error("The vault changed meanwhile. Read it again and try once more.")]
    VaultChanged,
    #[error("{0}")]
    Protected(&'static str),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Files(#[from] FilesError),
    #[error(transparent)]
    Db(DbError),
}

impl AccountError {
    pub(crate) fn invalid(field: &'static str, message: &'static str) -> Self {
        Self::Invalid { field, message }
    }
}

impl From<DbError> for AccountError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound => Self::NotFound,
            other => Self::Db(other),
        }
    }
}

impl AsProblem for AccountError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::NotFound => ProblemType::NotFound,
            Self::Unauthorized => ProblemType::Unauthorized,
            Self::Forbidden => ProblemType::Forbidden,
            Self::NotYourself { .. } | Self::InvalidViewer => ProblemType::ValidationFailed,
            Self::MarkedForDeletion => ProblemType::MarkedForDeletion,
            Self::GroupNameTaken => ProblemType::NameTaken,
            Self::Invalid { .. } => ProblemType::ValidationFailed,
            Self::LastUnlocker => ProblemType::LastUnlocker,
            Self::VaultChanged => ProblemType::VaultChanged,
            Self::Protected(_) => ProblemType::Protected,
            Self::Auth(err) => err.problem_type(),
            Self::Files(err) => err.problem_type(),
            Self::Db(_) => ProblemType::Internal,
        }
    }

    fn extend(&self, problem: &mut Problem) {
        match self {
            Self::NotYourself { field } => {
                problem.errors = vec![FieldError::new(*field, self.to_string())];
            }
            Self::GroupNameTaken => {
                problem.errors = vec![FieldError::new("/name", self.to_string())];
            }
            Self::InvalidViewer => {
                problem.errors = vec![FieldError::new("", self.to_string())];
            }
            Self::Invalid { field, message } => {
                problem.errors = vec![FieldError::new(*field, *message)];
            }
            Self::Auth(err) => err.extend(problem),
            Self::Files(err) => err.extend(problem),
            _ => {}
        }
    }
}
