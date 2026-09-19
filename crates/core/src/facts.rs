//! The shared fact row.
//!
//! A fact is Valle's unit of recorded knowledge: *this subject stands in this
//! relation to this object, and here is where that came from*. Every service
//! that produces one — an extractor reading a filing, a Solana tracer reading
//! the ledger, an enrichment pass over what is already stored — writes the
//! same row into the same table, so the shape lives here rather than in each
//! of them.
//!
//! [`Fact`] mirrors `sql/newsch/facts.sql` column for column:
//!
//! ```sql
//! CREATE TABLE IF NOT EXISTS gumpla.facts
//! (
//!     fact_id String,
//!     family LowCardinality(String),
//!     name LowCardinality(String),
//!     subject_type LowCardinality(String),
//!     subject_id String,
//!     subject_name Nullable(String),
//!     predicate LowCardinality(String),
//!     object_type Nullable(String),
//!     object_id Nullable(String),
//!     object_name Nullable(String),
//!     value_string Nullable(String),
//!     value_number Nullable(Float64),
//!     value_unit Nullable(String),
//!     value_date Nullable(DateTime64(3)),
//!     confidence Float32,
//!     provenance_json String,
//!     props_json String,
//!     flags_json String,
//!     observed_at DateTime64(3)
//! )
//! ENGINE = MergeTree
//! ORDER BY (family, name, subject_type, subject_id, predicate, observed_at, fact_id);
//! ```
//!
//! The database and table a deployment writes into are not named here: those
//! are pinned by a service's configuration, and a shared type that knew its
//! own destination would be a shared type that could be pointed somewhere
//! else.
//!
//! # Serialization
//!
//! `Serialize` produces exactly one ClickHouse `JSONEachRow` row. Timestamps
//! are rendered in the one format `DateTime64(3)` parses, and `Option` maps
//! onto `Nullable`. A producer therefore never has to know how ClickHouse
//! wants a timestamp written, which is the failure this module exists to stop
//! happening once per service.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

/// The columns of `gumpla.facts`, in the order the table declares them.
///
/// Kept here so a producer can assert its serialization matches the table
/// without restating the schema.
pub const FACT_COLUMNS: [&str; 19] = [
    "fact_id",
    "family",
    "name",
    "subject_type",
    "subject_id",
    "subject_name",
    "predicate",
    "object_type",
    "object_id",
    "object_name",
    "value_string",
    "value_number",
    "value_unit",
    "value_date",
    "confidence",
    "provenance_json",
    "props_json",
    "flags_json",
    "observed_at",
];

/// Confidence for a fact read directly off a source of record rather than
/// inferred from one.
///
/// A decoded ledger transaction is what happened; a filing says what it says.
/// Uncertainty about *interpretation* belongs in `flags_json`, so that a
/// reader filtering on full confidence does not silently lose recorded truth.
pub const OBSERVED_CONFIDENCE: f32 = 1.0;

/// One row of `gumpla.facts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub fact_id: String,
    pub family: String,
    pub name: String,
    pub subject_type: String,
    pub subject_id: String,
    pub subject_name: Option<String>,
    pub predicate: String,
    pub object_type: Option<String>,
    pub object_id: Option<String>,
    pub object_name: Option<String>,
    pub value_string: Option<String>,
    pub value_number: Option<f64>,
    pub value_unit: Option<String>,
    #[serde(with = "clickhouse_timestamp::option")]
    pub value_date: Option<DateTime<Utc>>,
    pub confidence: f32,
    pub provenance_json: String,
    pub props_json: String,
    pub flags_json: String,
    #[serde(with = "clickhouse_timestamp")]
    pub observed_at: DateTime<Utc>,
}

impl Fact {
    /// Starts a fact from the parts every fact must have.
    ///
    /// Confidence is an argument rather than a default because it is a claim
    /// about the fact, and a producer that never thought about it is exactly
    /// the producer that should not get 1.0 for free. Use
    /// [`OBSERVED_CONFIDENCE`] when the fact is read rather than inferred.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        fact_id: impl Into<String>,
        family: impl Into<String>,
        name: impl Into<String>,
        subject_type: impl Into<String>,
        subject_id: impl Into<String>,
        predicate: impl Into<String>,
        confidence: f32,
        observed_at: DateTime<Utc>,
    ) -> Self {
        Self {
            fact_id: fact_id.into(),
            family: family.into(),
            name: name.into(),
            subject_type: subject_type.into(),
            subject_id: subject_id.into(),
            subject_name: None,
            predicate: predicate.into(),
            object_type: None,
            object_id: None,
            object_name: None,
            value_string: None,
            value_number: None,
            value_unit: None,
            value_date: None,
            confidence,
            provenance_json: EMPTY_JSON.to_owned(),
            props_json: EMPTY_JSON.to_owned(),
            flags_json: EMPTY_JSON.to_owned(),
            observed_at,
        }
    }

    /// Names what the subject stands in relation to.
    #[must_use]
    pub fn about(mut self, object_type: impl Into<String>, object_id: impl Into<String>) -> Self {
        self.object_type = Some(object_type.into());
        self.object_id = Some(object_id.into());
        self
    }

    /// Human-readable labels for subject and object, when known. These are
    /// conveniences for a reader, never identity.
    #[must_use]
    pub fn named(
        mut self,
        subject_name: Option<String>,
        object_name: Option<String>,
    ) -> Self {
        self.subject_name = subject_name;
        self.object_name = object_name;
        self
    }

    #[must_use]
    pub fn with_string(mut self, value: impl Into<String>) -> Self {
        self.value_string = Some(value.into());
        self
    }

    /// A quantity and the unit it is denominated in. Without the unit the
    /// number is a bare quantity of nothing in particular, so they are set
    /// together.
    #[must_use]
    pub fn with_number(mut self, value: f64, unit: Option<String>) -> Self {
        self.value_number = Some(value);
        self.value_unit = unit;
        self
    }

    /// When the fact was true, as against `observed_at`, which is when it was
    /// recorded.
    #[must_use]
    pub fn with_date(mut self, at: DateTime<Utc>) -> Self {
        self.value_date = Some(at);
        self
    }

    /// Where the fact came from: enough for a reader to go back to the source.
    #[must_use]
    pub fn with_provenance(mut self, provenance: &serde_json::Value) -> Self {
        self.provenance_json = provenance.to_string();
        self
    }

    /// Everything about the fact that is not a column.
    #[must_use]
    pub fn with_props(mut self, props: &serde_json::Value) -> Self {
        self.props_json = props.to_string();
        self
    }

    /// Qualifications a reader must apply — what was assumed, what could not
    /// be resolved, what makes this row unlike its neighbors.
    #[must_use]
    pub fn with_flags(mut self, flags: &serde_json::Value) -> Self {
        self.flags_json = flags.to_string();
        self
    }
}

const EMPTY_JSON: &str = "{}";

/// Derives a deterministic fact id from the parts that identify a fact.
///
/// Two producers that reach the same underlying fact — overlapping traces of
/// neighboring addresses, a re-run over the same document — must agree on its
/// id, or deduplication has nothing to work with. Hashing identity rather than
/// generating an id is what makes duplicate rows byte-identical and therefore
/// collapsible by a `ReplacingMergeTree`, a `GROUP BY`, or a later dedupe
/// pass.
///
/// Include the fact's family, name, and predicate among `parts` along with
/// whatever locates it in its source, so that a second kind of fact over the
/// same source material cannot collide with the first. Parts are
/// length-delimited, so `["ab", "c"]` and `["a", "bc"]` hash differently.
pub fn derive_fact_id<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}

/// `DateTime64(3)` as ClickHouse reads and writes it in `JSONEachRow`.
///
/// UTC throughout: the column carries no zone of its own, so a producer that
/// wrote a local time would be writing a silently wrong instant.
pub mod clickhouse_timestamp {
    use super::{DateTime, NaiveDateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) const FORMAT: &str = "%Y-%m-%d %H:%M:%S%.3f";

    pub fn serialize<S: Serializer>(at: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&at.format(FORMAT).to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DateTime<Utc>, D::Error> {
        let rendered = String::deserialize(deserializer)?;
        NaiveDateTime::parse_from_str(&rendered, FORMAT)
            .map(|naive| naive.and_utc())
            .map_err(D::Error::custom)
    }

    /// The same encoding for a `Nullable(DateTime64(3))` column.
    pub mod option {
        use super::{DateTime, Deserialize, Deserializer, Serializer, Utc};

        pub fn serialize<S: Serializer>(
            at: &Option<DateTime<Utc>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match at {
                Some(at) => super::serialize(at, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<DateTime<Utc>>, D::Error> {
            let rendered = Option::<String>::deserialize(deserializer)?;
            rendered
                .map(|rendered| {
                    chrono::NaiveDateTime::parse_from_str(&rendered, super::FORMAT)
                        .map(|naive| naive.and_utc())
                        .map_err(serde::de::Error::custom)
                })
                .transpose()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact() -> Fact {
        Fact::new(
            "fact-1",
            "solana",
            "spl_token_transfer",
            "wallet",
            "SenderWallet",
            "transferred_to",
            OBSERVED_CONFIDENCE,
            DateTime::from_timestamp(1_700_000_000, 123_000_000).unwrap(),
        )
        .about("wallet", "ReceiverWallet")
        .with_number(1.5, Some("MintAddress".to_owned()))
    }

    #[test]
    fn a_fact_serializes_to_exactly_the_columns_of_the_table() {
        let row: serde_json::Value = serde_json::to_value(fact()).unwrap();
        let object = row.as_object().unwrap();

        for column in FACT_COLUMNS {
            assert!(object.contains_key(column), "missing column {column}");
        }
        assert_eq!(
            object.len(),
            FACT_COLUMNS.len(),
            "a key the table has no column for: {object:?}"
        );
    }

    #[test]
    fn timestamps_render_the_way_clickhouse_parses_datetime64() {
        let row: serde_json::Value = serde_json::to_value(fact()).unwrap();
        assert_eq!(row["observed_at"], "2023-11-14 22:13:20.123");
    }

    #[test]
    fn a_nullable_column_with_no_value_is_json_null() {
        let row: serde_json::Value = serde_json::to_value(fact()).unwrap();

        assert!(row["subject_name"].is_null());
        assert!(row["value_string"].is_null());
        assert!(row["value_date"].is_null());
    }

    #[test]
    fn a_row_survives_a_round_trip() {
        let original = fact().with_date(DateTime::from_timestamp(1_600_000_000, 0).unwrap());
        let rendered = serde_json::to_string(&original).unwrap();
        let parsed: Fact = serde_json::from_str(&rendered).unwrap();

        assert_eq!(parsed, original);
    }

    #[test]
    fn json_columns_default_to_an_empty_object_not_an_empty_string() {
        // `props_json String` is not nullable, and `""` is not parseable JSON
        // for anything reading the column back.
        let fact = fact();
        for rendered in [&fact.provenance_json, &fact.props_json, &fact.flags_json] {
            let parsed: serde_json::Value = serde_json::from_str(rendered).unwrap();
            assert!(parsed.is_object());
        }
    }

    #[test]
    fn the_same_identity_derives_the_same_id() {
        let parts = ["solana", "spl_token_transfer", "transferred_to", "sig", "0"];
        assert_eq!(derive_fact_id(parts), derive_fact_id(parts));
    }

    #[test]
    fn parts_are_delimited_so_neighbouring_values_cannot_collide() {
        assert_ne!(derive_fact_id(["ab", "c"]), derive_fact_id(["a", "bc"]));
    }
}
