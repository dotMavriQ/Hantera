//! Hantera keeps its own time types (chrono, in `domain`). These wrappers let them travel through
//! `db::query!` as the text the schema stores: instants as RFC 3339 UTC, days as `YYYY-MM-DD`.

use std::ops::Deref;

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use laravel::db::{Decode, Nullable, Row, Value};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct At(pub DateTime<Utc>);

impl At {
    #[must_use]
    pub fn text(self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Secs, false)
    }
}

impl Deref for At {
    type Target = DateTime<Utc>;

    fn deref(&self) -> &DateTime<Utc> {
        &self.0
    }
}

impl From<DateTime<Utc>> for At {
    fn from(at: DateTime<Utc>) -> Self {
        Self(at)
    }
}

impl From<At> for DateTime<Utc> {
    fn from(at: At) -> Self {
        at.0
    }
}

impl Decode for At {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        let text = String::decode(row, index)?;
        let at = DateTime::parse_from_rfc3339(&text)
            .map_err(|error| laravel::Error::msg(format!("bad timestamp {text:?}: {error}")))?;
        Ok(Self(at.with_timezone(&Utc)))
    }
}

impl Nullable for At {
    fn null() -> Value<'static> {
        <String as Nullable>::null()
    }
}

impl From<At> for Value<'_> {
    fn from(at: At) -> Self {
        at.text().into()
    }
}

impl From<&At> for Value<'_> {
    fn from(at: &At) -> Self {
        at.text().into()
    }
}

impl From<&&At> for Value<'_> {
    fn from(at: &&At) -> Self {
        at.text().into()
    }
}

impl Serialize for At {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub NaiveDate);

impl Deref for Day {
    type Target = NaiveDate;

    fn deref(&self) -> &NaiveDate {
        &self.0
    }
}

impl From<NaiveDate> for Day {
    fn from(day: NaiveDate) -> Self {
        Self(day)
    }
}

impl From<Day> for NaiveDate {
    fn from(day: Day) -> Self {
        day.0
    }
}

impl Decode for Day {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        let text = String::decode(row, index)?;
        let day = text
            .parse()
            .map_err(|error| laravel::Error::msg(format!("bad day {text:?}: {error}")))?;
        Ok(Self(day))
    }
}

impl Nullable for Day {
    fn null() -> Value<'static> {
        <String as Nullable>::null()
    }
}

impl From<Day> for Value<'_> {
    fn from(day: Day) -> Self {
        day.0.to_string().into()
    }
}

impl From<&Day> for Value<'_> {
    fn from(day: &Day) -> Self {
        day.0.to_string().into()
    }
}

impl From<&&Day> for Value<'_> {
    fn from(day: &&Day) -> Self {
        day.0.to_string().into()
    }
}

impl Serialize for Day {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for At {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        DateTime::<Utc>::deserialize(deserializer).map(Self)
    }
}

impl<'de> Deserialize<'de> for Day {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        NaiveDate::deserialize(deserializer).map(Self)
    }
}

impl PartialEq<NaiveDate> for Day {
    fn eq(&self, other: &NaiveDate) -> bool {
        self.0 == *other
    }
}

impl PartialOrd<NaiveDate> for Day {
    fn partial_cmp(&self, other: &NaiveDate) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(other)
    }
}

impl std::ops::Sub<NaiveDate> for Day {
    type Output = chrono::TimeDelta;

    fn sub(self, other: NaiveDate) -> chrono::TimeDelta {
        self.0 - other
    }
}

impl std::ops::Sub for Day {
    type Output = chrono::TimeDelta;

    fn sub(self, other: Self) -> chrono::TimeDelta {
        self.0 - other.0
    }
}

impl std::ops::Sub<chrono::TimeDelta> for At {
    type Output = Self;

    fn sub(self, delta: chrono::TimeDelta) -> Self {
        Self(self.0 - delta)
    }
}

impl std::ops::Add<chrono::TimeDelta> for At {
    type Output = Self;

    fn add(self, delta: chrono::TimeDelta) -> Self {
        Self(self.0 + delta)
    }
}

impl std::ops::Sub for At {
    type Output = chrono::TimeDelta;

    fn sub(self, other: Self) -> chrono::TimeDelta {
        self.0 - other.0
    }
}
