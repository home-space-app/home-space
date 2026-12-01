//! Rows travel as JSON. Postgres writes them with `to_jsonb` (UUIDs dashed, bytes as `\x…`,
//! times with an offset, booleans as `true`); SQLite with `json_object` (blobs as hex, times as
//! fixed-width text, booleans as 0 or 1, JSON columns as text). The target's column kinds decide
//! how each value is read back, so a row from either backend applies to either.

use serde_json::Value as Json;
use sqlx::{Postgres, Sqlite, postgres::PgArguments, query::Query, sqlite::SqliteArguments};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::schema::Kind;
use crate::{
    DbError,
    params::{DbTime, JsonText, TextList},
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Null,
    Uuid(Uuid),
    Bytes(Vec<u8>),
    Time(OffsetDateTime),
    Bool(bool),
    Int(i64),
    Text(String),
    /// Serialized again after parsing, so equal documents compare equal.
    Json(String),
    TextArray(Vec<String>),
}

pub(crate) fn decode(kind: Kind, json: &Json) -> Result<Value, DbError> {
    if json.is_null() {
        return Ok(Value::Null);
    }
    let value = match kind {
        Kind::Uuid => Value::Uuid(uuid_of(json)?),
        Kind::Bytes => Value::Bytes(bytes_of(json)?),
        Kind::Time => Value::Time(time_of(json)?),
        Kind::Bool => Value::Bool(match json {
            Json::Bool(value) => *value,
            Json::Number(number) => number.as_i64() == Some(1),
            _ => return Err(DbError::Invalid),
        }),
        Kind::Int => Value::Int(json.as_i64().ok_or(DbError::Invalid)?),
        Kind::Text => Value::Text(match json {
            Json::String(text) => text.clone(),
            other => other.to_string(),
        }),
        Kind::Json => {
            let document = match json {
                Json::String(text) => {
                    serde_json::from_str::<Json>(text).map_err(|_| DbError::Invalid)?
                }
                other => other.clone(),
            };
            Value::Json(document.to_string())
        }
        Kind::TextArray => Value::TextArray(match json {
            Json::String(text) => serde_json::from_str(text).map_err(|_| DbError::Invalid)?,
            other => serde_json::from_value(other.clone()).map_err(|_| DbError::Invalid)?,
        }),
    };
    Ok(value)
}

fn text_of(json: &Json) -> Result<&str, DbError> {
    json.as_str().ok_or(DbError::Invalid)
}

fn uuid_of(json: &Json) -> Result<Uuid, DbError> {
    Uuid::parse_str(text_of(json)?).map_err(|_| DbError::Invalid)
}

/// Hex from SQLite, `\x`-prefixed hex from Postgres `bytea`, or a dashed UUID from a Postgres
/// `uuid` column that lands in a SQLite `BLOB`.
fn bytes_of(json: &Json) -> Result<Vec<u8>, DbError> {
    let text = text_of(json)?;
    if let Ok(uuid) = Uuid::try_parse(text)
        && text.contains('-')
    {
        return Ok(uuid.as_bytes().to_vec());
    }
    from_hex(text.strip_prefix("\\x").unwrap_or(text))
}

fn from_hex(text: &str) -> Result<Vec<u8>, DbError> {
    if !text.len().is_multiple_of(2) {
        return Err(DbError::Invalid);
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or(DbError::Invalid)
        })
        .collect()
}

fn time_of(json: &Json) -> Result<OffsetDateTime, DbError> {
    OffsetDateTime::parse(text_of(json)?, &Rfc3339).map_err(|_| DbError::Invalid)
}

pub(crate) type PgQuery<'q> = Query<'q, Postgres, PgArguments>;
pub(crate) type SqliteQuery<'q> = Query<'q, Sqlite, SqliteArguments>;

pub(crate) fn bind_postgres<'q>(query: PgQuery<'q>, kind: Kind, value: &'q Value) -> PgQuery<'q> {
    match (kind, value) {
        (Kind::Uuid, Value::Null) => query.bind(None::<Uuid>),
        (Kind::Bytes, Value::Null) => query.bind(None::<Vec<u8>>),
        (Kind::Time, Value::Null) => query.bind(None::<DbTime>),
        (Kind::Bool, Value::Null) => query.bind(None::<bool>),
        (Kind::Int, Value::Null) => query.bind(None::<i64>),
        (Kind::Text, Value::Null) => query.bind(None::<String>),
        (Kind::Json, Value::Null) => query.bind(None::<JsonText<'_>>),
        (Kind::TextArray, Value::Null) => query.bind(None::<TextList>),
        (_, value) => bind_present_postgres(query, value),
    }
}

fn bind_present_postgres<'q>(query: PgQuery<'q>, value: &'q Value) -> PgQuery<'q> {
    match value {
        Value::Null => query.bind(None::<String>),
        Value::Uuid(uuid) => query.bind(*uuid),
        Value::Bytes(bytes) => query.bind(bytes.as_slice()),
        Value::Time(time) => query.bind(DbTime(*time)),
        Value::Bool(flag) => query.bind(*flag),
        Value::Int(number) => query.bind(*number),
        Value::Text(text) => query.bind(text.as_str()),
        Value::Json(json) => query.bind(JsonText(json)),
        Value::TextArray(texts) => query.bind(TextList::from(texts.clone())),
    }
}

/// SQLite columns are `BLOB`, `INTEGER` or `TEXT`; their kinds were read from the SQLite schema,
/// so only those kinds reach this function.
pub(crate) fn bind_sqlite<'q>(query: SqliteQuery<'q>, value: &'q Value) -> SqliteQuery<'q> {
    match value {
        Value::Null => query.bind(None::<String>),
        Value::Uuid(uuid) => query.bind(uuid.as_bytes().as_slice()),
        Value::Bytes(bytes) => query.bind(bytes.as_slice()),
        Value::Time(time) => query.bind(DbTime(*time)),
        Value::Bool(flag) => query.bind(*flag),
        Value::Int(number) => query.bind(*number),
        Value::Text(text) => query.bind(text.as_str()),
        Value::Json(json) => query.bind(json.as_str()),
        Value::TextArray(texts) => query.bind(serde_json::to_string(texts).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn uuids_decode_from_either_backend() {
        let id = Uuid::now_v7();
        let dashed = json!(id.to_string());
        let hex = json!(id.simple().to_string().to_uppercase());
        assert_eq!(decode(Kind::Uuid, &dashed).ok(), Some(Value::Uuid(id)));
        assert_eq!(decode(Kind::Uuid, &hex).ok(), Some(Value::Uuid(id)));
        assert_eq!(
            decode(Kind::Bytes, &dashed).ok(),
            Some(Value::Bytes(id.as_bytes().to_vec()))
        );
    }

    #[test]
    fn bytes_decode_from_bytea_and_hex() {
        assert_eq!(
            decode(Kind::Bytes, &json!("\\x0aff")).ok(),
            Some(Value::Bytes(vec![0x0a, 0xff]))
        );
        assert_eq!(
            decode(Kind::Bytes, &json!("0AFF")).ok(),
            Some(Value::Bytes(vec![0x0a, 0xff]))
        );
        assert!(decode(Kind::Bytes, &json!("0af")).is_err());
    }

    #[test]
    fn times_with_an_offset_and_fixed_width_text_are_the_same_instant() {
        let postgres = decode(Kind::Time, &json!("2026-12-01T21:00:00.5+01:00"));
        let sqlite = decode(Kind::Time, &json!("2026-12-01T20:00:00.500000Z"));
        assert_eq!(postgres.ok(), sqlite.ok());
    }

    #[test]
    fn json_and_arrays_written_as_text_by_sqlite_are_read_as_values() {
        assert_eq!(
            decode(Kind::Json, &json!("{\"a\":1}")).ok(),
            Some(Value::Json("{\"a\":1}".to_owned()))
        );
        assert_eq!(
            decode(Kind::TextArray, &json!("[\"pwd\"]")).ok(),
            Some(Value::TextArray(vec!["pwd".to_owned()]))
        );
        assert_eq!(
            decode(Kind::Text, &json!(["pwd"])).ok(),
            Some(Value::Text("[\"pwd\"]".to_owned()))
        );
    }

    #[test]
    fn booleans_are_true_false_or_one_zero() {
        assert_eq!(decode(Kind::Bool, &json!(1)).ok(), Some(Value::Bool(true)));
        assert_eq!(
            decode(Kind::Bool, &json!(false)).ok(),
            Some(Value::Bool(false))
        );
    }
}
