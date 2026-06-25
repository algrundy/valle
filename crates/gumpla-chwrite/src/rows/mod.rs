use std::collections::HashMap;

use anyhow::{Context, anyhow};
use clickhouse::Row;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};

pub type CsvRecord = HashMap<String, String>;

#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct EntityRow {
    pub entity_id: String,
    pub entity_type: String,
    pub canonical_name: String,
    pub artifact_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub external_id: Option<String>,
    pub confidence: f32,
    #[serde(with = "clickhouse::serde::time::datetime64::millis")]
    pub observed_at: OffsetDateTime,
    pub properties_json: String,
}

// #[derive(Debug, Clone, Row, Serialize, Deserialize)]
// pub struct EntityAliasRow {
//     pub alias_id: String,
//     pub entity_id: String,
//     pub entity_type: String,
//     pub alias: String,
//     pub normalized_alias: String,
//     pub alias_type: String,
//     pub source_kind: String,
//     pub source_id: String,
//     pub confidence: f32,
//     #[serde(with = "clickhouse::serde::time::datetime64::millis")]
//     pub observed_at: OffsetDateTime,
//     pub properties_json: String,
// }

#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct EntityTopicMembershipRow {
    pub membership_id: String,
    pub entity_id: String,
    pub entity_type: String,
    pub topic_id: String,
    pub topic_type: String,
    pub confidence: f32,
    pub source_kind: String,
    pub source_id: String,
    #[serde(with = "clickhouse::serde::time::datetime64::millis")]
    pub observed_at: OffsetDateTime,
    pub properties_json: String,
}

#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct FactRow {
    pub fact_id: String,
    pub fact_type: String,
    pub subject_type: String,
    pub subject_id: String,
    pub predicate: String,
    pub object_type: String,
    pub object_id: String,
    pub value_string: Option<String>,
    pub value_number: Option<f64>,
    #[serde(with = "clickhouse::serde::time::datetime64::millis::option")]
    pub value_date: Option<OffsetDateTime>,
    pub confidence: f32,
    pub source_kind: String,
    pub source_id: String,
    pub artifact_id: String,
    pub evidence_ref: String,
    #[serde(with = "clickhouse::serde::time::datetime64::millis")]
    pub observed_at: OffsetDateTime,
    pub properties_json: String,
}

impl TryFrom<CsvRecord> for EntityRow {
    type Error = anyhow::Error;

    fn try_from(row: CsvRecord) -> anyhow::Result<Self> {
        Ok(Self {
            entity_id: required(&row, "entity_id")?,
            entity_type: required(&row, "entity_type")?,
            canonical_name: required(&row, "canonical_name")?,
            artifact_id: required(&row, "artifact_id")?,
            source_kind: required(&row, "source_kind")?,
            source_id: required(&row, "source_id")?,
            external_id: optional_string(&row, "external_id"),
            confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),
            observed_at: required_datetime(&row, "observed_at")?,
            properties_json: properties_json(&row),
        })
    }
}

// impl TryFrom<CsvRecord> for EntityAliasRow {
//     type Error = anyhow::Error;

//     fn try_from(row: CsvRecord) -> anyhow::Result<Self> {
//         Ok(Self {
//             alias_id: required(&row, "alias_id")?,
//             entity_id: required(&row, "entity_id")?,
//             entity_type: required(&row, "entity_type")?,
//             alias: required(&row, "alias")?,
//             normalized_alias: required(&row, "normalized_alias")?,
//             alias_type: required(&row, "alias_type")?,
//             source_kind: required(&row, "source_kind")?,
//             source_id: required(&row, "source_id")?,
//             confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),
//             observed_at: required_datetime(&row, "observed_at")?,
//             properties_json: properties_json(&row),
//         })
//     }
// }

impl TryFrom<CsvRecord> for EntityTopicMembershipRow {
    type Error = anyhow::Error;

    fn try_from(row: CsvRecord) -> anyhow::Result<Self> {
        Ok(Self {
            membership_id: required(&row, "membership_id")?,
            entity_id: required(&row, "entity_id")?,
            entity_type: required(&row, "entity_type")?,
            topic_id: required(&row, "topic_id")?,
            topic_type: required(&row, "topic_type")?,
            confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),
            source_kind: required(&row, "source_kind")?,
            source_id: required(&row, "source_id")?,
            observed_at: required_datetime(&row, "observed_at")?,
            properties_json: properties_json(&row),
        })
    }
}

impl TryFrom<CsvRecord> for FactRow {
    type Error = anyhow::Error;

    fn try_from(row: CsvRecord) -> anyhow::Result<Self> {
        Ok(Self {
            fact_id: required(&row, "fact_id")?,
            fact_type: required(&row, "fact_type")?,
            subject_type: required(&row, "subject_type")?,
            subject_id: required(&row, "subject_id")?,
            predicate: required(&row, "predicate")?,
            object_type: required(&row, "object_type")?,
            object_id: required(&row, "object_id")?,
            value_string: optional_string(&row, "value_string"),
            value_number: optional_f64(&row, "value_number")?,
            value_date: optional_datetime(&row, "value_date")?,
            confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),
            source_kind: required(&row, "source_kind")?,
            source_id: required(&row, "source_id")?,
            artifact_id: required_or_default(&row, "artifact_id"),
            evidence_ref: required_or_default(&row, "evidence_ref"),
            observed_at: required_datetime(&row, "observed_at")?,
            properties_json: properties_json(&row),
        })
    }
}

fn required(row: &CsvRecord, key: &str) -> anyhow::Result<String> {
    let value = row
        .get(key)
        .ok_or_else(|| anyhow!("missing required column `{key}`"))?
        .trim()
        .to_string();

    if value.is_empty() {
        anyhow::bail!("required column `{key}` is empty");
    }

    Ok(value)
}

fn required_or_default(row: &CsvRecord, key: &str) -> String {
    row.get(key)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

fn optional_string(row: &CsvRecord, key: &str) -> Option<String> {
    row.get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn optional_f32(row: &CsvRecord, key: &str) -> anyhow::Result<Option<f32>> {
    optional_string(row, key)
        .map(|v| {
            v.parse::<f32>()
                .with_context(|| format!("invalid f32 in `{key}`: {v}"))
        })
        .transpose()
}

fn optional_f64(row: &CsvRecord, key: &str) -> anyhow::Result<Option<f64>> {
    optional_string(row, key)
        .map(|v| {
            v.parse::<f64>()
                .with_context(|| format!("invalid f64 in `{key}`: {v}"))
        })
        .transpose()
}

fn required_datetime(row: &CsvRecord, key: &str) -> anyhow::Result<OffsetDateTime> {
    let value = required(row, key)?;
    parse_datetime(&value).with_context(|| format!("invalid DateTime64 value in `{key}`: {value}"))
}

fn optional_datetime(row: &CsvRecord, key: &str) -> anyhow::Result<Option<OffsetDateTime>> {
    optional_string(row, key)
        .map(|v| {
            parse_datetime(&v).with_context(|| format!("invalid DateTime64 value in `{key}`: {v}"))
        })
        .transpose()
}

fn properties_json(row: &CsvRecord) -> String {
    optional_string(row, "properties_json").unwrap_or_else(|| "{}".to_string())
}

fn parse_datetime(value: &str) -> anyhow::Result<OffsetDateTime> {
    // existing Rfc3339
    if let Ok(dt) = OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339) {
        return Ok(dt);
    }

    // existing ClickHouse-ish
    let full = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    if let Ok(dt) = PrimitiveDateTime::parse(value, &full) {
        return Ok(dt.assume_utc());
    }

    // existing date-only
    let date_only = format_description!("[year]-[month]-[day]");
    if let Ok(date) = time::Date::parse(value, &date_only) {
        return Ok(date.midnight().assume_utc());
    }

    // FEC MMDDYYYY format
    if value.len() == 8 && value.chars().all(|c| c.is_ascii_digit()) {
        let month: u8 = value[0..2].parse()?;
        let day: u8 = value[2..4].parse()?;
        let year: i32 = value[4..8].parse()?;
        let date = time::Date::from_calendar_date(year, time::Month::try_from(month)?, day)?;
        return Ok(date.midnight().assume_utc());
    }

    Err(anyhow!("unsupported datetime format: {value}"))
}
