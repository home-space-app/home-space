mod rejection;
mod response;

pub use response::with_instance;

use protocol::{AsProblem, FieldError, Problem, ProblemType};

use accounts::AccountError;
use auth::AuthError;
use files::FilesError;
use monitoring::MonitorError;
use search::SearchError;
use shares::ShareError;

const RECONNECT_AFTER_SECS: u64 = 30;
/// By then a proxy with both instances as upstreams has moved on to the primary.
const NOT_PRIMARY_RETRY_SECS: u64 = 5;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("authentication required")]
    Unauthorized,
    #[error("not allowed")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("too many connections are open for this account")]
    TooManyConnections,
    #[error("this server does not answer on this host")]
    UnknownHost,
    #[error("this site is not available")]
    TenantUnavailable,
    #[error("this server does not serve the web client, so apps cannot sign in in the browser")]
    BrowserLoginUnavailable,
    #[error("this server is a secondary copy of the primary and takes no requests")]
    NotPrimary,
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    UnsupportedMediaType(String),
    #[error("{0}")]
    BodyTooLarge(String),
    #[error("this endpoint does not take this method")]
    MethodNotAllowed,
    #[error("{}", describe(.0))]
    Invalid(Vec<FieldError>),
    #[error("the range lies outside the file of {size} bytes")]
    RangeNotSatisfiable { size: u64 },
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Files(#[from] FilesError),
    #[error(transparent)]
    Search(#[from] SearchError),
    #[error(transparent)]
    Accounts(#[from] AccountError),
    #[error(transparent)]
    Shares(#[from] ShareError),
    #[error(transparent)]
    Monitor(#[from] MonitorError),
    #[error("internal error: {0}")]
    Internal(String),
}

fn describe(errors: &[FieldError]) -> String {
    let details: Vec<&str> = errors.iter().map(|error| error.detail.as_str()).collect();
    details.join("; ")
}

impl From<Vec<FieldError>> for ApiError {
    fn from(errors: Vec<FieldError>) -> Self {
        Self::Invalid(errors)
    }
}

impl ApiError {
    pub fn invalid(pointer: &str, detail: impl Into<String>) -> Self {
        Self::Invalid(vec![FieldError::new(pointer, detail)])
    }

    pub fn problem(&self) -> Problem {
        let kind = self.problem_type();
        let detail = if kind.hides_detail() {
            kind.title().to_owned()
        } else {
            self.to_string()
        };
        let mut problem = Problem::new(kind, detail);
        self.extend(&mut problem);
        problem
    }
}

impl AsProblem for ApiError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::Unauthorized => ProblemType::Unauthorized,
            Self::Forbidden => ProblemType::Forbidden,
            Self::NotFound => ProblemType::NotFound,
            Self::TooManyConnections => ProblemType::TooManyConnections,
            Self::UnknownHost => ProblemType::UnknownHost,
            Self::TenantUnavailable => ProblemType::TenantUnavailable,
            Self::BrowserLoginUnavailable => ProblemType::BrowserLoginUnavailable,
            Self::NotPrimary => ProblemType::NotPrimary,
            Self::BadRequest(_) => ProblemType::BadRequest,
            Self::UnsupportedMediaType(_) => ProblemType::UnsupportedMediaType,
            Self::BodyTooLarge(_) => ProblemType::TooLarge,
            Self::MethodNotAllowed => ProblemType::MethodNotAllowed,
            Self::Invalid(_) => ProblemType::ValidationFailed,
            Self::RangeNotSatisfiable { .. } => ProblemType::RangeNotSatisfiable,
            Self::Auth(err) => err.problem_type(),
            Self::Files(err) => err.problem_type(),
            Self::Search(err) => err.problem_type(),
            Self::Accounts(err) => err.problem_type(),
            Self::Shares(err) => err.problem_type(),
            Self::Monitor(err) => err.problem_type(),
            Self::Internal(_) => ProblemType::Internal,
        }
    }

    fn extend(&self, problem: &mut Problem) {
        match self {
            Self::Invalid(errors) => problem.errors.clone_from(errors),
            Self::TooManyConnections => problem.retry_after = Some(RECONNECT_AFTER_SECS),
            Self::NotPrimary => problem.retry_after = Some(NOT_PRIMARY_RETRY_SECS),
            Self::Auth(err) => err.extend(problem),
            Self::Files(err) => err.extend(problem),
            Self::Search(err) => err.extend(problem),
            Self::Accounts(err) => err.extend(problem),
            Self::Shares(err) => err.extend(problem),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
