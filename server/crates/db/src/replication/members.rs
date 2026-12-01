//! The instances of a cluster and its promotions (both replicated), and how far each
//! secondary got (local to the primary).

use std::collections::HashSet;

use sqlx::AssertSqlSafe;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    LogOp,
    schema::Kind,
    value::{self, Value},
};
use crate::{Db, DbError, NodeId, UserId, params::DbTime};

/// An instance of the cluster, with its progress if it is a secondary of this primary.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Member {
    pub id: Uuid,
    pub name: String,
    pub url: Option<String>,
    pub created_at: OffsetDateTime,
    pub last_seen_at: Option<OffsetDateTime>,
    pub applied_seq: Option<i64>,
    pub pending_blobs: Option<i64>,
    pub version: Option<String>,
}

/// One promotion: from `first_seq` on, the log was written by `member_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Epoch {
    pub epoch: i64,
    pub member_id: Uuid,
    pub first_seq: i64,
}

/// A file written in a stretch of this instance's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WrittenFile {
    pub owner: UserId,
    pub id: NodeId,
}

const MEMBERS: &str = "SELECT m.id, m.name, m.url, m.created_at, p.last_seen_at, p.applied_seq, \
                       p.pending_blobs, p.version \
                       FROM cluster_members m LEFT JOIN cluster_progress p ON p.member_id = m.id";
const PAGE: i64 = 1000;

impl Db {
    pub async fn add_member(&self, name: &str, token_hash: &[u8]) -> Result<Member, DbError> {
        let id = Uuid::now_v7();
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO cluster_members (id, name, token_hash, created_at) \
             VALUES ($1, $2, $3, $4)"
        )
        .bind(id)
        .bind(name)
        .bind(token_hash)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(drop))?;
        self.members()
            .await?
            .into_iter()
            .find(|member| member.id == id)
            .ok_or(DbError::NotFound)
    }

    pub async fn remove_member(&self, name: &str) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let id = on_backend!(tx.conn(), |conn| {
            sqlx::query_scalar::<_, Uuid>(
                "DELETE FROM cluster_members WHERE name = $1 RETURNING id",
            )
            .bind(name)
            .fetch_optional(conn)
            .await
        })?;
        if let Some(id) = id {
            on_backend!(tx.conn(), |conn| sqlx::query(
                "DELETE FROM cluster_progress WHERE member_id = $1"
            )
            .bind(id)
            .execute(conn)
            .await
            .map(drop))?;
        }
        tx.commit().await?;
        Ok(id.is_some())
    }

    pub async fn members(&self) -> Result<Vec<Member>, DbError> {
        let members = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, Member>(AssertSqlSafe(format!("{MEMBERS} ORDER BY m.name")))
                .fetch_all(pool)
                .await
        })?;
        Ok(members)
    }

    pub async fn member_by_token(&self, token_hash: &[u8]) -> Result<Option<Member>, DbError> {
        let member = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, Member>(AssertSqlSafe(format!("{MEMBERS} WHERE m.token_hash = $1")))
                .bind(token_hash)
                .fetch_optional(pool)
                .await
        })?;
        Ok(member)
    }

    /// Records that a secondary asked for more of the log, and how far it got.
    pub async fn touch_member(
        &self,
        id: Uuid,
        applied_seq: Option<i64>,
        pending_blobs: Option<i64>,
        version: &str,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO cluster_progress \
             (member_id, last_seen_at, applied_seq, pending_blobs, version) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (member_id) DO UPDATE SET last_seen_at = excluded.last_seen_at, \
             applied_seq = COALESCE(excluded.applied_seq, cluster_progress.applied_seq), \
             pending_blobs = COALESCE(excluded.pending_blobs, cluster_progress.pending_blobs), \
             version = excluded.version"
        )
        .bind(id)
        .bind(DbTime::now())
        .bind(applied_seq)
        .bind(pending_blobs)
        .bind(version)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    /// Records where the other instances reach a member, if that changed. On a primary this is
    /// a replicated change, so it is written only when it differs.
    pub async fn set_member_url(&self, id: Uuid, url: &str) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE cluster_members SET url = $2 WHERE id = $1 AND (url IS NULL OR url <> $2)"
        )
        .bind(id)
        .bind(url)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    /// The promotions so far, oldest first.
    pub async fn epochs(&self) -> Result<Vec<Epoch>, DbError> {
        let epochs = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, Epoch>(
                "SELECT epoch, member_id, first_seq FROM cluster_epochs ORDER BY epoch",
            )
            .fetch_all(pool)
            .await
        })?;
        Ok(epochs)
    }

    /// The files this instance's log wrote content for from `from_seq` on: on an old primary,
    /// the files its replacement never got.
    pub async fn files_written_since(&self, from_seq: i64) -> Result<Vec<WrittenFile>, DbError> {
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        let mut after = from_seq - 1;
        loop {
            let entries = self.log_entries(after, PAGE).await?;
            let Some(last) = entries.last() else {
                break;
            };
            after = last.seq;
            for entry in &entries {
                if entry.table == "nodes" && entry.op == LogOp::Upsert && entry.blob_id.is_some() {
                    let file = WrittenFile {
                        owner: UserId(uuid_of(&entry.row["owner_id"])?),
                        id: NodeId(uuid_of(&entry.row["id"])?),
                    };
                    if seen.insert(file) {
                        files.push(file);
                    }
                }
            }
        }
        Ok(files)
    }
}

fn uuid_of(json: &serde_json::Value) -> Result<Uuid, DbError> {
    match value::decode(Kind::Uuid, json)? {
        Value::Uuid(id) => Ok(id),
        _ => Err(DbError::Invalid),
    }
}
