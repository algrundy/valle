use anyhow::Result;
use blake3::Hasher;
use csv::Writer;
use virlang::{EntityRef, FactRecord, FactSink};
use serde_json::json;
use std::{collections::BTreeMap, fs::File, path::Path};

/// Canonical single-table fact ledger CSV writer.
///
/// The sink owns runtime/system columns like fact_id serialization. gumlang
/// only emits semantic FactRecord values.
pub struct FactCsvSink {
    writer: Writer<File>,
    rows_written: u64,
}

impl FactCsvSink {
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let mut writer = csv::WriterBuilder::new().from_path(path)?;
        writer.write_record([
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
        ])?;
        Ok(Self {
            writer,
            rows_written: 0,
        })
    }

    pub fn finish(mut self) -> Result<u64> {
        self.writer.flush()?;
        Ok(self.rows_written)
    }
}

impl FactSink for FactCsvSink {
    fn emit_fact(&mut self, fact: FactRecord) -> Result<()> {
        let row = FactCsvRow::from_record(fact)?;
        self.writer.write_record(row.as_record())?;
        self.rows_written += 1;
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct FactCsvRow {
    fact_id: String,
    family: String,
    name: String,
    subject_type: String,
    subject_id: String,
    subject_name: String,
    predicate: String,
    object_type: String,
    object_id: String,
    object_name: String,
    value_string: String,
    value_number: String,
    value_unit: String,
    value_date: String,
    confidence: String,
    provenance_json: String,
    props_json: String,
    flags_json: String,
}

impl FactCsvRow {
    fn from_record(fact: FactRecord) -> Result<Self> {
        let (subject_type, subject_id, subject_name) = entity_columns(fact.subject.as_ref());
        let (object_type, object_id, object_name) = entity_columns(fact.object.as_ref());

        let value_string = value(&fact.values, "value_string");
        let value_number = value(&fact.values, "value_number");
        let value_unit = value(&fact.values, "value_unit");
        let value_date = value(&fact.values, "value_date");

        let provenance_json = serde_json::to_string(&fact.provenance)?;
        let props_json = serde_json::to_string(&fact.props)?;
        let flags_json = serde_json::to_string(&fact.flags)?;

        let fact_id = deterministic_fact_id(&fact, &subject_id, &object_id, &props_json);

        Ok(Self {
            fact_id,
            family: fact.fact_family,
            name: fact.fact_name,
            subject_type,
            subject_id,
            subject_name,
            predicate: fact.predicate,
            object_type,
            object_id,
            object_name,
            value_string,
            value_number,
            value_unit,
            value_date,
            confidence: fact.confidence.to_string(),
            provenance_json,
            props_json,
            flags_json,
        })
    }

    fn as_record(&self) -> [&str; 18] {
        [
            &self.fact_id,
            &self.family,
            &self.name,
            &self.subject_type,
            &self.subject_id,
            &self.subject_name,
            &self.predicate,
            &self.object_type,
            &self.object_id,
            &self.object_name,
            &self.value_string,
            &self.value_number,
            &self.value_unit,
            &self.value_date,
            &self.confidence,
            &self.provenance_json,
            &self.props_json,
            &self.flags_json,
        ]
    }
}

fn entity_columns(entity: Option<&EntityRef>) -> (String, String, String) {
    entity
        .map(|e| {
            (
                e.entity_type.clone(),
                e.entity_id.clone(),
                e.display.clone().unwrap_or_default(),
            )
        })
        .unwrap_or_default()
}

fn value(values: &BTreeMap<String, String>, key: &str) -> String {
    values.get(key).cloned().unwrap_or_default()
}

fn deterministic_fact_id(
    fact: &FactRecord,
    subject_id: &str,
    object_id: &str,
    props_json: &str,
) -> String {
    let payload = json!({
        "family": fact.fact_family,
        "name": fact.fact_name,
        "subject_id": subject_id,
        "predicate": fact.predicate,
        "object_id": object_id,
        "values": fact.values,
        "props": props_json,
        "provenance": fact.provenance,
    });

    let mut hasher = Hasher::new();
    hasher.update(payload.to_string().as_bytes());
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_basic_fact_row() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("facts.csv");
        let mut sink = FactCsvSink::create(&path)?;
        let mut values = BTreeMap::new();
        values.insert("value_number".to_string(), "42".to_string());
        let mut props = BTreeMap::new();
        props.insert("qtrs".to_string(), "1".to_string());
        sink.emit_fact(FactRecord {
            fact_family: "measurement".to_string(),
            fact_name: "sec_reported".to_string(),
            subject: Some(EntityRef {
                entity_type: "company".to_string(),
                entity_id: "sec_company:123".to_string(),
                display: Some("MDB".to_string()),
            }),
            predicate: "reported".to_string(),
            object: None,
            values,
            props,
            provenance: vec!["num".to_string()],
            flags: Vec::new(),
            confidence: 1.0,
        })?;
        assert_eq!(sink.finish()?, 1);
        let content = std::fs::read_to_string(path)?;
        assert!(content.contains("measurement"));
        assert!(content.contains("sec_reported"));
        assert!(content.contains("sec_company:123"));
        assert!(content.contains(r#"{""qtrs"":""1""}"#));
        Ok(())
    }
}
