//! Asking another instance: a secondary its primary for the log, a snapshot and blobs; any
//! instance the others for their status; a new primary its predecessor to hand over.

use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use reqwest::StatusCode;
use uuid::Uuid;

use crate::{
    ClusterError, VERSION,
    wire::{self, Handover, Hello, HelloQuery, LogBatch, RecoveredQuery, SnapshotLine, Status},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longer than the longest wait a log request asks for.
const LOG_TIMEOUT: Duration = Duration::from_secs(wire::MAX_WAIT_SECS + 30);

/// How long asking for another instance's status may take; it is asked every few seconds.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct PeerClient {
    http: reqwest::Client,
    base: String,
    token: String,
    epoch: Option<i64>,
}

/// What a log request found.
#[derive(Clone, Debug, PartialEq)]
pub enum LogReply {
    Batch(LogBatch),
    /// The primary no longer has the entries after this secondary's position.
    Stale,
}

impl PeerClient {
    pub fn new(url: &str, token: &str) -> Result<Self, ClusterError> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()?;
        Ok(Self {
            http,
            base: url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            epoch: None,
        })
    }

    /// Tells the other instance which epoch this one knows of.
    #[must_use]
    pub fn at_epoch(mut self, epoch: i64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .header(wire::VERSION_HEADER, VERSION);
        match self.epoch {
            Some(epoch) => request.header(wire::EPOCH_HEADER, epoch),
            None => request,
        }
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::GET, path)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::POST, path)
    }

    /// Signs in to the primary; `url` is where the others reach this instance.
    pub async fn hello(&self, url: Option<&str>) -> Result<Hello, ClusterError> {
        let query = HelloQuery {
            url: url.map(str::to_owned),
        };
        let response = checked(self.get(wire::HELLO).query(&query).send().await?).await?;
        Ok(response.json().await?)
    }

    pub async fn status(&self) -> Result<Status, ClusterError> {
        let request = self.get(wire::STATUS).timeout(STATUS_TIMEOUT);
        Ok(checked(request.send().await?).await?.json().await?)
    }

    /// Asks the primary to stop taking writes, so this instance can take over.
    pub async fn handover(&self) -> Result<Handover, ClusterError> {
        Ok(checked(self.post(wire::HANDOVER).send().await?)
            .await?
            .json()
            .await?)
    }

    /// Lets a primary take writes again after a handover that did not finish.
    pub async fn resume(&self) -> Result<(), ClusterError> {
        checked(self.post(wire::RESUME).send().await?).await?;
        Ok(())
    }

    /// Sends a file to the owner's Lost & Found on the primary. `false` when the primary
    /// refused it (no such owner, no room), so the caller can go on with the rest.
    pub async fn recover<S>(&self, query: &RecoveredQuery, body: S) -> Result<bool, ClusterError>
    where
        S: Stream<Item = std::io::Result<Bytes>> + Send + Sync + 'static,
    {
        let response = self
            .post(wire::RECOVERED)
            .query(query)
            .body(reqwest::Body::wrap_stream(body))
            .send()
            .await?;
        if response.status().is_client_error() && response.status() != StatusCode::UNAUTHORIZED {
            let detail = response.text().await.unwrap_or_default();
            tracing::warn!(path = %query.path, %detail, "the primary refused a recovered file");
            return Ok(false);
        }
        checked(response).await?;
        Ok(true)
    }

    pub async fn log(
        &self,
        after: i64,
        wait: u64,
        pending_blobs: i64,
    ) -> Result<LogReply, ClusterError> {
        let response = self
            .get(wire::LOG)
            .query(&[
                ("after", after),
                ("wait", i64::try_from(wait).unwrap_or(0)),
                ("pending_blobs", pending_blobs),
            ])
            .timeout(LOG_TIMEOUT)
            .send()
            .await?;
        if response.status() == StatusCode::GONE {
            return Ok(LogReply::Stale);
        }
        Ok(LogReply::Batch(checked(response).await?.json().await?))
    }

    /// The snapshot's lines as they arrive.
    pub async fn snapshot(
        &self,
    ) -> Result<impl Stream<Item = Result<SnapshotLine, ClusterError>> + use<>, ClusterError> {
        let response = checked(self.get(wire::SNAPSHOT).send().await?).await?;
        Ok(lines(response.bytes_stream().map_err(ClusterError::from)))
    }

    /// The blob's content, or `None` when the primary does not have it (any more).
    pub async fn blob(
        &self,
        blob_id: Uuid,
    ) -> Result<Option<impl Stream<Item = Result<Bytes, reqwest::Error>> + use<>>, ClusterError>
    {
        let response = self
            .get(&format!("{}/{blob_id}", wire::BLOBS))
            .send()
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(checked(response).await?.bytes_stream()))
    }
}

async fn checked(response: reqwest::Response) -> Result<reqwest::Response, ClusterError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let unauthorized = status == StatusCode::UNAUTHORIZED;
    let detail = response.text().await.unwrap_or_default();
    Err(if unauthorized {
        ClusterError::Unauthorized
    } else {
        ClusterError::Refused {
            status: status.as_u16(),
            detail,
        }
    })
}

/// Splits a byte stream into newline-separated JSON lines.
fn lines<S>(bytes: S) -> impl Stream<Item = Result<SnapshotLine, ClusterError>>
where
    S: Stream<Item = Result<Bytes, ClusterError>>,
{
    let bytes = Box::pin(bytes);
    futures_util::stream::unfold(
        (bytes, Vec::<u8>::new(), false),
        |(mut bytes, mut buffer, mut done)| async move {
            loop {
                if let Some(end) = buffer.iter().position(|&byte| byte == b'\n') {
                    let line = buffer.drain(..=end).collect::<Vec<_>>();
                    let parsed = serde_json::from_slice::<SnapshotLine>(&line)
                        .map_err(|err| ClusterError::Invalid(err.to_string()));
                    return Some((parsed, (bytes, buffer, done)));
                }
                if done {
                    if buffer.iter().all(u8::is_ascii_whitespace) {
                        return None;
                    }
                    let rest = std::mem::take(&mut buffer);
                    let parsed = serde_json::from_slice::<SnapshotLine>(&rest)
                        .map_err(|err| ClusterError::Invalid(err.to_string()));
                    return Some((parsed, (bytes, buffer, done)));
                }
                match bytes.next().await {
                    Some(Ok(chunk)) => buffer.extend_from_slice(&chunk),
                    Some(Err(err)) => return Some((Err(err), (bytes, buffer, true))),
                    None => done = true,
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::*;

    #[tokio::test]
    async fn lines_are_parsed_across_chunk_boundaries() {
        let chunks = [
            "{\"start\":{\"seq\":3,\"ep",
            "och\":1}}\n{\"row\":{\"table\":\"users\",\"row\":{\"id\":1}}}\n",
        ]
        .map(|chunk| Ok::<_, ClusterError>(Bytes::from(chunk)));
        let parsed = lines(stream::iter(chunks))
            .try_collect::<Vec<_>>()
            .await
            .expect("lines");
        assert_eq!(
            parsed,
            [
                SnapshotLine::Start { seq: 3, epoch: 1 },
                SnapshotLine::Row {
                    table: "users".to_owned(),
                    row: serde_json::json!({"id": 1}),
                },
            ]
        );
    }
}
