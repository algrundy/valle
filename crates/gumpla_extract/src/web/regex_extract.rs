use anyhow::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct RegexRule {
    pub name: String,
    pub pattern: String,

    /// output_field -> capture name or capture index string
    #[serde(default)]
    pub fields: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegexResult {
    pub name: String,
    pub records: Vec<HashMap<String, String>>,
}

pub fn extract_regex(text: &str, rules: &[RegexRule]) -> Result<Vec<RegexResult>> {
    let mut out = Vec::with_capacity(rules.len());

    for rule in rules {
        let re = Regex::new(&rule.pattern)?;
        let mut records = Vec::new();

        for caps in re.captures_iter(text) {
            let mut record = HashMap::new();

            for (field, capture_ref) in &rule.fields {
                let value = resolve_capture(&caps, capture_ref);
                record.insert(field.clone(), value);
            }

            records.push(record);
        }

        out.push(RegexResult {
            name: rule.name.clone(),
            records,
        });
    }

    Ok(out)
}

fn resolve_capture(caps: &regex::Captures<'_>, capture_ref: &str) -> String {
    if let Some(value) = caps.name(capture_ref) {
        return value.as_str().to_string();
    }

    if let Ok(index) = capture_ref.parse::<usize>() {
        return caps
            .get(index)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
    }

    String::new()
}
