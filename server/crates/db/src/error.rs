#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("not found")]
    NotFound,
    #[error("conflict")]
    Conflict,
    #[error("stale")]
    Stale,
    #[error("invalid value")]
    Invalid,
    #[error(
        "a SQLite database takes no password: unset HOMESPACE_DB_PASSWORD and \
         HOMESPACE_DB_PASSWORD_FILE"
    )]
    PasswordForSqlite,
    /// A write on a primary that was fenced: it is handing over or was replaced.
    #[error("{}", crate::replication::FENCED)]
    Fenced,
    /// A stored value the server cannot read back, such as malformed JSON.
    #[error("stored value is unreadable: {0}")]
    Unreadable(String),
    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("database error: {0}")]
    Sqlx(sqlx::Error),
}

impl From<sqlx::Error> for DbError {
    fn from(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::RowNotFound => Self::NotFound,
            sqlx::Error::Database(db) if db.message().contains(crate::replication::FENCED) => {
                Self::Fenced
            }
            sqlx::Error::Database(db) if db.is_unique_violation() => Self::Conflict,
            sqlx::Error::Database(db) if db.is_check_violation() => Self::Invalid,
            sqlx::Error::Database(db) if db.is_foreign_key_violation() => Self::NotFound,
            _ => Self::Sqlx(err),
        }
    }
}
