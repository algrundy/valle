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
