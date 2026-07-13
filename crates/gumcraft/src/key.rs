use anyhow::{Result, anyhow};
use csv::StringRecord;
use std::collections::HashMap;

pub type Row = HashMap<String, String>;

pub fn record_to_row(headers: &StringRecord, record: &StringRecord) -> Row {
    headers
        .iter()
        .zip(record.iter())
        .map(|(h, v)| (h.to_string(), v.to_string()))
        .collect()
}

pub fn compound_key(row: &Row, fields: &[String]) -> Result<String> {
    let mut parts = Vec::with_capacity(fields.len());

    for field in fields {
        let value = row
            .get(field)
            .ok_or_else(|| anyhow!("missing key field: {field}"))?;

        parts.push(value.as_str());
    }

    Ok(parts.join("\u{1f}"))
}
