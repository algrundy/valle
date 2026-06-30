use std::collections::HashMap;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use clickhouse::Row;
use serde::{Deserialize, Serialize};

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
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub properties_json: String,
}

impl InsertDebug for EntityRow {
    fn insert_debug(&self) -> String {
        format!(
            "\
entity_id_len={}
entity_type_len={}
canonical_name_len={}
artifact_id_len={}
source_kind_len={}
source_id_len={}
external_id_len={:?}
properties_json_len={}
observed_at={}
confidence={}
entity_id={:?}
canonical_name={:?}",
            self.entity_id.as_bytes().len(),
            self.entity_type.as_bytes().len(),
            self.canonical_name.as_bytes().len(),
            self.artifact_id.as_bytes().len(),
            self.source_kind.as_bytes().len(),
            self.source_id.as_bytes().len(),
            self.external_id.as_ref().map(|s| s.as_bytes().len()),
            self.properties_json.as_bytes().len(),
            self.observed_at,
            self.confidence,
            self.entity_id,
            self.canonical_name,
        )
    }
}

pub trait InsertDebug {
    fn insert_debug(&self) -> String;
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
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub observed_at: DateTime<Utc>,
    pub properties_json: String,
}

impl InsertDebug for EntityTopicMembershipRow {
    fn insert_debug(&self) -> String {
        "nuttin".to_string()
    }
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
    pub value_unit: Option<String>,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis::option")]
    pub value_date: Option<DateTime<Utc>>,
    pub confidence: f32,
    pub source_kind: String,
    pub source_id: String,
    pub artifact_id: String,
    pub evidence_ref: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub properties_json: String,
}

impl InsertDebug for FactRow {
    fn insert_debug(&self) -> String {
        "nuttin".to_string()
    }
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
            observed_at: normalize_datetime64(&row, "observed_at")?,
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
            observed_at: normalize_datetime64(&row, "observed_at")?,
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
            value_unit: optional_string(&row, "value_unit"),
            value_date: optional_datetime(&row, "value_date")?,
            confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),
            source_kind: required(&row, "source_kind")?,
            source_id: required(&row, "source_id")?,
            artifact_id: required_or_default(&row, "artifact_id"),
            evidence_ref: required_or_default(&row, "evidence_ref"),
            observed_at: normalize_datetime64(&row, "observed_at")?,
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

fn format_clickhouse_datetime64(dt: chrono::DateTime<chrono::Utc>) -> String {
    dt.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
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

// fn required_datetime(row: &CsvRecord, key: &str) -> anyhow::Result<DateTime<Utc>> {
//     let value = required(row, key)?;
//     parse_datetime(&value).with_context(|| format!("invalid DateTime64 value in `{key}`: {value}"))
// }

fn normalize_datetime64(row: &CsvRecord, key: &str) -> Result<DateTime<Utc>> {
    let value = required(row, key)?;
    parse_datetime_value(&value)
        .with_context(|| format!("invalid DateTime64 value in `{key}`: {value}"))
}

fn optional_datetime(row: &CsvRecord, key: &str) -> Result<Option<DateTime<Utc>>> {
    let Some(value) = optional_string(row, key) else {
        return Ok(None);
    };

    parse_datetime_value(&value)
        .map(Some)
        .with_context(|| format!("invalid DateTime64 value in `{key}`: {value}"))
}

fn properties_json(row: &CsvRecord) -> String {
    optional_string(row, "properties_json").unwrap_or_else(|| "{}".to_string())
}

fn parse_datetime_value(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();

    if value.is_empty() {
        return None;
    }

    // RFC3339
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt.with_timezone(&Utc));
    }

    // YYYYMMDD
    if value.len() == 8 && value.chars().all(|c| c.is_ascii_digit()) {
        let date = chrono::NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(
            date.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }

    // YYYY-MM-DD
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(
            date.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }

    // YYYY-MM-DD HH:MM:SS
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    }

    // YYYY-MM-DD HH:MM:SS.f
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    }

    None
}
