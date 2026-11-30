use sqlx::{
    Database, Encode, Postgres, Sqlite, Type, encode::IsNull, error::BoxDynError,
    postgres::PgTypeInfo, sqlite::SqliteTypeInfo,
};
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::NodeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DbTime(pub(crate) OffsetDateTime);

impl DbTime {
    pub(crate) fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    fn to_fixed_width_utc_text(self) -> String {
        let utc = self.0.to_offset(UtcOffset::UTC);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
            utc.year(),
            u8::from(utc.month()),
            utc.day(),
            utc.hour(),
            utc.minute(),
            utc.second(),
            utc.microsecond()
        )
    }
}

impl From<OffsetDateTime> for DbTime {
    fn from(time: OffsetDateTime) -> Self {
        Self(time)
    }
}

impl Type<Postgres> for DbTime {
    fn type_info() -> PgTypeInfo {
        <OffsetDateTime as Type<Postgres>>::type_info()
    }
}

impl Encode<'_, Postgres> for DbTime {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        Encode::<Postgres>::encode_by_ref(&self.0, buf)
    }
}

impl Type<Sqlite> for DbTime {
    fn type_info() -> SqliteTypeInfo {
        <String as Type<Sqlite>>::type_info()
    }
}

impl Encode<'_, Sqlite> for DbTime {
    fn encode_by_ref(
        &self,
        buf: &mut <Sqlite as Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.to_fixed_width_utc_text(), buf)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IdList(Vec<Uuid>);

impl IdList {
    fn to_json_array_of_hex(&self) -> String {
        let quoted = self
            .0
            .iter()
            .map(|id| format!("\"{}\"", id.simple()))
            .collect::<Vec<_>>();
        format!("[{}]", quoted.join(","))
    }
}

impl FromIterator<Uuid> for IdList {
    fn from_iter<I: IntoIterator<Item = Uuid>>(ids: I) -> Self {
        Self(ids.into_iter().collect())
    }
}

impl<'a> FromIterator<&'a NodeId> for IdList {
    fn from_iter<I: IntoIterator<Item = &'a NodeId>>(ids: I) -> Self {
        ids.into_iter().map(|id| id.0).collect()
    }
}

impl Type<Postgres> for IdList {
    fn type_info() -> PgTypeInfo {
        <Vec<Uuid> as Type<Postgres>>::type_info()
    }
}

impl Encode<'_, Postgres> for IdList {
    fn encode_by_ref(
        &self,
        buf: &mut <Postgres as Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        Encode::<Postgres>::encode_by_ref(&self.0, buf)
    }
}

impl Type<Sqlite> for IdList {
    fn type_info() -> SqliteTypeInfo {
        <String as Type<Sqlite>>::type_info()
    }
}

impl Encode<'_, Sqlite> for IdList {
    fn encode_by_ref(
        &self,
        buf: &mut <Sqlite as Database>::ArgumentBuffer,
    ) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.to_json_array_of_hex(), buf)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn sqlite_time_has_one_width_whatever_the_fraction_and_offset() {
        let whole = DbTime(datetime!(2026-11-30 19:31:00 UTC));
        let fraction = DbTime(datetime!(2026-11-30 21:31:00.5 +02:00));
        assert_eq!(
            whole.to_fixed_width_utc_text(),
            "2026-11-30T19:31:00.000000Z"
        );
        assert_eq!(
            fraction.to_fixed_width_utc_text(),
            "2026-11-30T19:31:00.500000Z"
        );
        assert!(whole.to_fixed_width_utc_text() < fraction.to_fixed_width_utc_text());
    }

    #[test]
    fn sqlite_time_keeps_microseconds_and_drops_nanoseconds() {
        let time = DbTime(datetime!(2026-01-02 03:04:05.123_456_789 UTC));
        assert_eq!(
            time.to_fixed_width_utc_text(),
            "2026-01-02T03:04:05.123456Z"
        );
    }

    #[test]
    fn sqlite_ids_are_a_json_array_of_hex() {
        let id = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
        assert_eq!(
            [id, id]
                .into_iter()
                .collect::<IdList>()
                .to_json_array_of_hex(),
            r#"["0123456789abcdef0123456789abcdef","0123456789abcdef0123456789abcdef"]"#
        );
        assert_eq!(
            std::iter::empty::<Uuid>()
                .collect::<IdList>()
                .to_json_array_of_hex(),
            "[]"
        );
    }
}
