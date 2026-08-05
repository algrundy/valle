use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use clickhouse::Row;
use serde::{Deserialize, Serialize};

pub type CsvRecord = HashMap<String, String>;

pub trait InsertDebug {
    fn insert_debug(&self) -> String;
}

#[derive(Debug, Clone, Row, Serialize, Deserialize)]
pub struct FactRow {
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
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis::option")]
    pub value_date: Option<DateTime<Utc>>,

    pub confidence: f32,

    pub provenance_json: String,
    pub props_json: String,
    pub flags_json: String,

    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub observed_at: DateTime<Utc>,
}

impl InsertDebug for FactRow {
    fn insert_debug(&self) -> String {
        format!(
            "fact_id={} family={} name={} subject={}:{} predicate={} object={:?}:{:?} value_number={:?} value_date={:?}",
            self.fact_id,
            self.family,
            self.name,
            self.subject_type,
            self.subject_id,
            self.predicate,
            self.object_type,
            self.object_id,
            self.value_number,
            self.value_date,
        )
    }
}

impl TryFrom<CsvRecord> for FactRow {
    type Error = anyhow::Error;

    fn try_from(row: CsvRecord) -> anyhow::Result<Self> {
        let observed_at = optional_datetime(&row, "observed_at")?.unwrap_or_else(Utc::now);

        Ok(Self {
            fact_id: required(&row, "fact_id")?,

            family: required(&row, "family")?,
            name: required(&row, "name")?,

            subject_type: required(&row, "subject_type")?,
            subject_id: required(&row, "subject_id")?,
            subject_name: optional_string(&row, "subject_name"),

            predicate: required(&row, "predicate")?,

            object_type: optional_string(&row, "object_type"),
            object_id: optional_string(&row, "object_id"),
            object_name: optional_string(&row, "object_name"),

            value_string: optional_string(&row, "value_string"),
            value_number: optional_f64(&row, "value_number")?,
            value_unit: optional_string(&row, "value_unit"),
            value_date: optional_datetime(&row, "value_date")?,

            confidence: optional_f32(&row, "confidence")?.unwrap_or(1.0),

            provenance_json: optional_string(&row, "provenance_json")
                .unwrap_or_else(|| "[]".to_string()),
            props_json: optional_string(&row, "props_json").unwrap_or_else(|| "{}".to_string()),
            flags_json: optional_string(&row, "flags_json").unwrap_or_else(|| "[]".to_string()),

            observed_at,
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

fn optional_datetime(row: &CsvRecord, key: &str) -> Result<Option<DateTime<Utc>>> {
    let Some(value) = optional_string(row, key) else {
        return Ok(None);
    };

    parse_datetime_value(&value)
        .map(Some)
        .ok_or_else(|| anyhow!("invalid DateTime64 value in `{key}`: {value}"))
}

fn parse_datetime_value(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();

    if value.is_empty() {
        return None;
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt.with_timezone(&Utc));
    }

    if value.len() == 8 && value.chars().all(|c| c.is_ascii_digit()) {
        let date = chrono::NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(
            date.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }

    if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(
            date.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }

    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    }

    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fact_ledger_row_without_observed_at() {
        let row = CsvRecord::from([
            ("fact_id".into(), "abc".into()),
            ("family".into(), "measurement".into()),
            ("name".into(), "sec_reported".into()),
            ("subject_type".into(), "company".into()),
            ("subject_id".into(), "sec_company:123".into()),
            ("subject_name".into(), "MDB".into()),
            ("predicate".into(), "reported".into()),
            ("object_type".into(), "financial_concept".into()),
            ("object_id".into(), "sec_concept:Assets:v1".into()),
            ("object_name".into(), "Assets".into()),
            ("value_number".into(), "42".into()),
            ("value_date".into(), "20250331".into()),
            ("confidence".into(), "1".into()),
            ("provenance_json".into(), r#"["num"]"#.into()),
            ("props_json".into(), r#"{"qtrs":"1"}"#.into()),
            ("flags_json".into(), "[]".into()),
        ]);

        let parsed = FactRow::try_from(row).unwrap();
        assert_eq!(parsed.family, "measurement");
        assert_eq!(parsed.name, "sec_reported");
        assert_eq!(parsed.value_number, Some(42.0));
        assert!(parsed.observed_at.timestamp() > 0);
    }
}
