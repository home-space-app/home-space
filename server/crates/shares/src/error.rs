use auth::AuthError;
use db::DbError;
use files::FilesError;
use protocol::{AsProblem, FieldError, Problem, ProblemType};

#[derive(Debug, thiserror::Error)]
pub enum ShareError {
    #[error("not found")]
    NotFound,
    #[error("no longer available")]
    Gone,
    #[error("the share needs its password")]
    Locked,
    #[error("a share cannot be for its owner")]
    OwnRecipient,
    #[error("a share is for at least one user or group")]
    NoRecipients,
    #[error("a link is not for named users or groups")]
    LinkWithRecipients,
    #[error("a share with users has no password")]
    PasswordForUsers,
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Files(#[from] FilesError),
    #[error(transparent)]
    Db(DbError),
}

impl From<DbError> for ShareError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound => Self::NotFound,
            other => Self::Db(other),
        }
    }
}

impl ShareError {
    fn field(&self) -> Option<&'static str> {
        match self {
            Self::OwnRecipient | Self::NoRecipients | Self::LinkWithRecipients => {
                Some("/recipients")
            }
            Self::PasswordForUsers => Some("/password"),
            _ => None,
        }
    }
}

impl AsProblem for ShareError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::NotFound => ProblemType::NotFound,
            Self::Gone => ProblemType::Gone,
            Self::Locked => ProblemType::Unauthorized,
            Self::OwnRecipient
            | Self::NoRecipients
            | Self::LinkWithRecipients
            | Self::PasswordForUsers => ProblemType::ValidationFailed,
            Self::Auth(err) => err.problem_type(),
            Self::Files(err) => err.problem_type(),
            Self::Db(_) => ProblemType::Internal,
        }
    }

    fn extend(&self, problem: &mut Problem) {
        if let Some(field) = self.field() {
            problem.errors = vec![FieldError::new(field, self.to_string())];
        }
        match self {
            Self::Auth(err) => err.extend(problem),
            Self::Files(err) => err.extend(problem),
            _ => {}
        }
    }
}
