//! Declarative, versioned fact mappings. Execution and database access belong
//! to the resident service; a definition contains no connection or SQL authority.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactBlueprint {
    pub rows: String,
    pub subject: FactField,
    pub predicate: String,
    pub object: FactField,
    pub evidence: FactField,
    #[serde(default)]
    pub when: Vec<FactCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_join: Option<EvidenceJoin>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactFieldScope {
    Document,
    #[default]
    Row,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactField {
    #[serde(default)]
    pub scope: FactFieldScope,
    pub pointer: String,
    #[serde(default)]
    pub prefix: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactCondition {
    pub field: FactField,
    pub equals: Value,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceJoin {
    pub rows: String,
    pub key: String,
}
fn pointer(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        value.len() <= 512
            && (value.is_empty() || value.starts_with('/'))
            && !value.chars().any(char::is_control),
        "invalid fact JSON pointer"
    );
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '~' {
            anyhow::ensure!(
                matches!(chars.next(), Some('0' | '1')),
                "invalid JSON pointer escape"
            );
        }
    }
    Ok(())
}
impl FactBlueprint {
    pub fn validate(&self) -> anyhow::Result<()> {
        pointer(&self.rows)?;
        crate::objects::validate_token("fact predicate", &self.predicate)?;
        anyhow::ensure!(
            self.predicate.len() <= 128 && self.when.len() <= 32,
            "fact definition exceeds limits"
        );
        for field in [&self.subject, &self.object, &self.evidence]
            .into_iter()
            .chain(self.when.iter().map(|c| &c.field))
        {
            pointer(&field.pointer)?;
            anyhow::ensure!(
                field.prefix.len() <= 128 && !field.prefix.chars().any(char::is_control),
                "invalid field prefix"
            );
        }
        for condition in &self.when {
            anyhow::ensure!(
                condition.field.prefix.is_empty() && condition.equals.is_string(),
                "conditions require an unprefixed string field and string value"
            );
        }
        if let Some(join) = &self.evidence_join {
            pointer(&join.rows)?;
            pointer(&join.key)?;
        }
        Ok(())
    }
}

/// Largest serialized evidence value one assertion may carry.
pub const MAXIMUM_EVIDENCE_BYTES: usize = 32 * 1024;
/// Largest evidence-join table a document may carry.
pub const MAXIMUM_JOIN_ROWS: usize = 100_000;

/// One assertion a blueprint maps from one selected row, before identity,
/// definition pinning or any write. The resident service and the dry-run
/// preview both build on exactly this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedFact {
    pub row: usize,
    pub source_record: String,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    pub evidence: Value,
}

/// Why a blueprint could not map part of a document. `row` is absent for a
/// document-level problem (the row selection, the evidence join, a bound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappingError {
    pub row: Option<usize>,
    pub source_record: Option<String>,
    /// `rows`, `subject`, `object`, `evidence`, `evidence_join` or `limits`.
    pub field: String,
    pub pointer: String,
    pub problem: String,
}

impl std::fmt::Display for MappingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.source_record {
            Some(record) => write!(formatter, "{record}: {} ({}) {}", self.field, self.pointer, self.problem),
            None => write!(formatter, "{} ({}) {}", self.field, self.pointer, self.problem),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintEvaluation {
    /// Rows the selection returned.
    pub rows: usize,
    /// Rows every `when` condition matched.
    pub matched: usize,
    pub facts: Vec<MappedFact>,
    /// At most the requested number of errors, in document order.
    pub errors: Vec<MappingError>,
    pub errors_total: usize,
}

impl BlueprintEvaluation {
    fn error(&mut self, limit: usize, error: MappingError) {
        self.errors_total += 1;
        if self.errors.len() < limit {
            self.errors.push(error);
        }
    }
}

fn selected<'a>(field: &FactField, document: &'a Value, row: &'a Value) -> Option<&'a Value> {
    match field.scope {
        FactFieldScope::Document => document,
        FactFieldScope::Row => row,
    }
    .pointer(&field.pointer)
}

/// A mapped text value, or why it is not one.
fn mapped_text(field: &FactField, document: &Value, row: &Value) -> Result<String, &'static str> {
    let value = match selected(field, document, row) {
        None => return Err("is missing"),
        Some(Value::String(value)) => value,
        Some(_) => return Err("is not text"),
    };
    if value.trim().is_empty() {
        return Err("is empty");
    }
    if value.len() > 2048 {
        return Err("is longer than 2048 bytes");
    }
    if value.chars().any(char::is_control) {
        return Err("contains control characters");
    }
    Ok(format!("{}{value}", field.prefix))
}

impl FactBlueprint {
    /// Maps one parsed document. Pure: no I/O, identity or persistence.
    ///
    /// Every selected row is attempted, so a preview can report each mapping
    /// error with its row, field and pointer. A caller that writes facts must
    /// refuse the whole batch when `errors_total` is not zero.
    pub fn evaluate(&self, document: &Value, maximum_rows: u32, error_limit: usize) -> BlueprintEvaluation {
        let mut evaluation = BlueprintEvaluation::default();
        let fatal = |evaluation: &mut BlueprintEvaluation, field: &str, pointer: &str, problem: String| {
            evaluation.error(error_limit, MappingError {
                row: None,
                source_record: None,
                field: field.into(),
                pointer: pointer.into(),
                problem,
            });
        };
        let Some(rows) = document.pointer(&self.rows).and_then(Value::as_array) else {
            fatal(&mut evaluation, "rows", &self.rows, "does not select an array".into());
            return evaluation;
        };
        evaluation.rows = rows.len();
        if rows.len() > maximum_rows as usize {
            fatal(&mut evaluation, "limits", &self.rows,
                format!("selects {} rows; the limit is {maximum_rows}", rows.len()));
            return evaluation;
        }
        let mut joined = std::collections::BTreeMap::new();
        if let Some(join) = &self.evidence_join {
            let Some(records) = document.pointer(&join.rows).and_then(Value::as_array) else {
                fatal(&mut evaluation, "evidence_join", &join.rows, "does not select an array".into());
                return evaluation;
            };
            if records.len() > MAXIMUM_JOIN_ROWS {
                fatal(&mut evaluation, "limits", &join.rows,
                    format!("joins {} records; the limit is {MAXIMUM_JOIN_ROWS}", records.len()));
                return evaluation;
            }
            for (index, record) in records.iter().enumerate() {
                match record.pointer(&join.key).and_then(Value::as_str) {
                    None => fatal(&mut evaluation, "evidence_join", &join.key,
                        format!("record {}/{index} has no text key", join.rows)),
                    Some(key) => {
                        if joined.insert(key, record).is_some() {
                            fatal(&mut evaluation, "evidence_join", &join.key,
                                format!("key `{key}` is ambiguous"));
                        }
                    }
                }
            }
            if evaluation.errors_total > 0 {
                return evaluation;
            }
        }
        for (index, row) in rows.iter().enumerate() {
            if !self
                .when
                .iter()
                .all(|condition| selected(&condition.field, document, row) == Some(&condition.equals))
            {
                continue;
            }
            evaluation.matched += 1;
            let source_record = format!("{}/{index}", self.rows);
            let mut failed = false;
            let mut field_error = |evaluation: &mut BlueprintEvaluation, field: &str, pointer: &str, problem: String| {
                failed = true;
                evaluation.error(error_limit, MappingError {
                    row: Some(index),
                    source_record: Some(source_record.clone()),
                    field: field.into(),
                    pointer: pointer.into(),
                    problem,
                });
            };
            let mut text = |evaluation: &mut BlueprintEvaluation, name: &str, field: &FactField| {
                mapped_text(field, document, row)
                    .map_err(|problem| field_error(evaluation, name, &field.pointer, problem.into()))
                    .ok()
            };
            let subject = text(&mut evaluation, "subject", &self.subject);
            let object = text(&mut evaluation, "object", &self.object);
            let locator = text(&mut evaluation, "evidence", &self.evidence);
            let (Some(subject), Some(object), Some(locator)) = (subject, object, locator) else {
                continue;
            };
            let evidence = match &self.evidence_join {
                Some(join) => match joined.get(locator.as_str()) {
                    Some(record) => (*record).clone(),
                    None => {
                        field_error(&mut evaluation, "evidence_join", &join.key,
                            format!("has no record with key `{locator}`"));
                        continue;
                    }
                },
                None => Value::String(locator),
            };
            if serde_json::to_vec(&evidence).map_or(true, |bytes| bytes.len() > MAXIMUM_EVIDENCE_BYTES) {
                field_error(&mut evaluation, "evidence", &self.evidence.pointer,
                    format!("is larger than {MAXIMUM_EVIDENCE_BYTES} bytes"));
                continue;
            }
            if failed {
                continue;
            }
            evaluation.facts.push(MappedFact {
                row: index,
                source_record,
                subject,
                predicate: self.predicate.clone(),
                object,
                evidence,
            });
        }
        evaluation
    }
}

#[cfg(test)]
mod evaluation_tests {
    use super::*;

    fn blueprint() -> FactBlueprint {
        serde_json::from_value(serde_json::json!({
            "rows": "/mentions", "subject": {"pointer": "/document_id"},
            "predicate": "mentions_identifier", "object": {"pointer": "/value", "prefix": "usdot:"},
            "evidence": {"pointer": "/span_key"}, "evidence_join": {"rows": "/spans", "key": "/span_key"},
            "when": [{"field": {"pointer": "/type"}, "equals": "USDOT"}]
        }))
        .unwrap()
    }

    #[test]
    fn every_row_is_attempted_and_each_error_names_its_row_field_and_pointer() {
        let document = serde_json::json!({
            "mentions": [
                {"type": "USDOT", "document_id": "document:a", "value": "348733", "span_key": "s1"},
                {"type": "PHONE", "document_id": "document:a", "value": "555", "span_key": "s1"},
                {"type": "USDOT", "document_id": "document:a", "value": 7, "span_key": "s1"},
                {"type": "USDOT", "document_id": "document:a", "value": "1", "span_key": "nope"}
            ],
            "spans": [{"span_key": "s1", "page": 49, "start": 92749, "end": 92761}]
        });
        let evaluation = blueprint().evaluate(&document, 100, 10);
        assert_eq!((evaluation.rows, evaluation.matched), (4, 3));
        assert_eq!(evaluation.facts.len(), 1);
        assert_eq!(evaluation.facts[0].object, "usdot:348733");
        assert_eq!(evaluation.facts[0].evidence["page"], 49);
        assert_eq!(evaluation.errors_total, 2);
        assert_eq!(evaluation.errors[0].source_record.as_deref(), Some("/mentions/2"));
        assert_eq!((evaluation.errors[0].field.as_str(), evaluation.errors[0].pointer.as_str()), ("object", "/value"));
        assert_eq!(evaluation.errors[0].problem, "is not text");
        assert_eq!(evaluation.errors[1].field, "evidence_join");
        assert!(evaluation.errors[1].problem.contains("`nope`"));
    }

    #[test]
    fn document_level_problems_stop_before_any_row() {
        let ambiguous = serde_json::json!({
            "mentions": [{"type": "USDOT", "document_id": "d", "value": "1", "span_key": "s1"}],
            "spans": [{"span_key": "s1"}, {"span_key": "s1"}]
        });
        let evaluation = blueprint().evaluate(&ambiguous, 100, 10);
        assert!(evaluation.facts.is_empty());
        assert_eq!(evaluation.errors[0].field, "evidence_join");
        let not_rows = blueprint().evaluate(&serde_json::json!({"mentions": {}}), 100, 10);
        assert_eq!(not_rows.errors[0].field, "rows");
        let too_many = blueprint().evaluate(&serde_json::json!({"mentions": [{}, {}]}), 1, 10);
        assert_eq!(too_many.errors[0].field, "limits");
    }
}
