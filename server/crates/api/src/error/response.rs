use axum::{
    body::Body,
    extract::Request,
    http::{
        HeaderValue, StatusCode,
        header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RETRY_AFTER},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};

use protocol::{AsProblem, PROBLEM_CONTENT_TYPE, Problem, ProblemType};

use super::ApiError;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.is_fenced() {
            // Reached the database after the primary was fenced, before the request guard
            // knew: the client retries like any request to a secondary.
            return Self::NotPrimary.into_response();
        }
        let problem = self.problem();
        match problem.kind() {
            Some(kind) if kind.hides_detail() => {
                tracing::error!(error = %self, "request failed");
            }
            Some(ProblemType::BodyInterrupted) => {
                tracing::warn!(error = %self, "request body interrupted");
            }
            _ => {}
        }
        let mut response = problem_response(&problem);
        if let Self::RangeNotSatisfiable { size } = self
            && let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}"))
        {
            response.headers_mut().insert(CONTENT_RANGE, value);
        }
        response.extensions_mut().insert(problem);
        response
    }
}

fn problem_response(problem: &Problem) -> Response {
    let status = problem
        .status
        .and_then(|status| StatusCode::from_u16(status).ok())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(problem).unwrap_or_default();
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(PROBLEM_CONTENT_TYPE));
    if let Some(seconds) = problem.retry_after {
        headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
    }
    response
}

pub async fn with_instance(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    if let Some(mut problem) = response.extensions_mut().remove::<Problem>() {
        problem.instance = Some(path);
        if let Ok(body) = serde_json::to_vec(&problem) {
            response.headers_mut().remove(CONTENT_LENGTH);
            *response.body_mut() = Body::from(body);
        }
    }
    response
}

impl ApiError {
    /// Whether a write failed because this primary was fenced. The database error is wrapped
    /// by whichever service ran into it, so it is recognised by what it says.
    fn is_fenced(&self) -> bool {
        self.problem_type() == ProblemType::Internal
            && self.to_string().contains(db::replication::FENCED)
    }
}
