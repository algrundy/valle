//! Label-based fact mappings over page-addressed document text.
//!
//! A mapping is data: each field names a page, a printed label and the type
//! of value expected after it, within a bounded window. Nothing here runs
//! arbitrary patterns or code. The evaluator returns the same
//! [`BlueprintEvaluation`] as row blueprints, so the preview and the resident
//! fact service treat both forms alike.
//!
//! Offsets are Unicode code points in `canonical_text`, the unit
//! `document-text-v1` uses for its page map, so an assertion's evidence span
//! addresses the same characters a reader of that artifact sees.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::fact_blueprints::{BlueprintEvaluation, MappedFact, MappingError};

const MAXIMUM_FIELDS: usize = 16;
const MAXIMUM_LABEL_CHARS: usize = 200;
const DEFAULT_WITHIN: u32 = 300;
const MAXIMUM_WITHIN: u32 = 2000;
const MAXIMUM_PAGE: u32 = 50;
/// Whitespace allowed between two label words (column gaps, a line break).
const MAXIMUM_LABEL_GAP: usize = 200;
/// Spaces allowed between a currency sign and its amount.
const MAXIMUM_MONEY_GAP: usize = 40;
const MAXIMUM_TEMPLATE_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelMapping {
    /// Template over field values, e.g. `tec-filing:{filing_id}`.
    pub subject: String,
    pub predicate: String,
    /// Template over field values, e.g. `{balance.currency}:{balance.cents}`.
    pub object: String,
    /// The document field whose exact span is the assertion's evidence.
    pub evidence_field: String,
    pub fields: Vec<LabelField>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelField {
    pub name: String,
    pub value: ValueKind,
    /// Document field: the 1-based page whose text is searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Document field: the printed label, matched word by word across any
    /// whitespace. It must occur exactly once on the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Document field: characters after the label searched for the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<u32>,
    /// Provenance field: JSON pointer into the acquisition record verified to
    /// describe this document (its `body_sha256` is the source's SHA-256).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// Provenance field: literal text that immediately precedes the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    /// `$` then digits with optional thousands commas and exactly two decimals.
    Money,
    /// `MM/DD/YYYY`.
    Date,
    /// A run of 1–20 ASCII digits.
    Digits,
}

impl ValueKind {
    fn name(self) -> &'static str {
        match self {
            Self::Money => "money",
            Self::Date => "date",
            Self::Digits => "digits",
        }
    }
}

fn token(name: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.is_empty()
            && value.len() <= 64
            && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
        "{name} `{value}` must be 1–64 lowercase letters, digits or underscores"
    );
    Ok(())
}

/// `{name}` or `{name.property}` placeholders in a template.
fn placeholders(template: &str) -> anyhow::Result<Vec<(String, Option<String>)>> {
    anyhow::ensure!(
        template.chars().count() <= MAXIMUM_TEMPLATE_CHARS && !template.chars().any(char::is_control),
        "template is too long or contains control characters"
    );
    let mut found = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let close = rest[open..]
            .find('}')
            .ok_or_else(|| anyhow::anyhow!("template `{template}` has an unclosed placeholder"))?;
        let inner = &rest[open + 1..open + close];
        let (name, property) = match inner.split_once('.') {
            Some((name, property)) => (name, Some(property.to_owned())),
            None => (inner, None),
        };
        found.push((name.to_owned(), property));
        rest = &rest[open + close + 1..];
    }
    anyhow::ensure!(!rest.contains('}'), "template `{template}` has an unmatched `}}`");
    Ok(found)
}

fn properties(kind: ValueKind) -> &'static [&'static str] {
    match kind {
        ValueKind::Money => &["amount", "cents", "currency", "text"],
        ValueKind::Date => &["iso", "text"],
        ValueKind::Digits => &["text"],
    }
}

impl LabelMapping {
    pub fn validate(&self) -> anyhow::Result<()> {
        crate::objects::validate_token("fact predicate", &self.predicate)?;
        anyhow::ensure!(
            !self.fields.is_empty() && self.fields.len() <= MAXIMUM_FIELDS,
            "a label mapping needs 1–{MAXIMUM_FIELDS} fields"
        );
        let mut kinds = BTreeMap::new();
        for field in &self.fields {
            token("field name", &field.name)?;
            anyhow::ensure!(
                kinds.insert(field.name.as_str(), field.value).is_none(),
                "field `{}` is declared twice",
                field.name
            );
            match (&field.page, &field.label, &field.provenance) {
                (Some(page), Some(label), None) => {
                    anyhow::ensure!(
                        (1..=MAXIMUM_PAGE).contains(page),
                        "field `{}` page must be 1–{MAXIMUM_PAGE}",
                        field.name
                    );
                    anyhow::ensure!(
                        !label.trim().is_empty()
                            && label.chars().count() <= MAXIMUM_LABEL_CHARS
                            && !label.chars().any(char::is_control),
                        "field `{}` label must be 1–{MAXIMUM_LABEL_CHARS} printable characters",
                        field.name
                    );
                    anyhow::ensure!(
                        field.within.is_none_or(|within| (1..=MAXIMUM_WITHIN).contains(&within)),
                        "field `{}` within must be 1–{MAXIMUM_WITHIN}",
                        field.name
                    );
                    anyhow::ensure!(field.after.is_none(), "field `{}`: `after` applies to provenance fields", field.name);
                }
                (None, None, Some(pointer)) => {
                    anyhow::ensure!(
                        pointer.starts_with('/') && pointer.len() <= 256 && !pointer.chars().any(char::is_control),
                        "field `{}` provenance must be a JSON pointer",
                        field.name
                    );
                    anyhow::ensure!(
                        field.after.as_ref().is_none_or(|after| !after.is_empty() && after.len() <= 128),
                        "field `{}` after must be 1–128 characters",
                        field.name
                    );
                    anyhow::ensure!(field.within.is_none(), "field `{}`: `within` applies to document fields", field.name);
                }
                _ => anyhow::bail!(
                    "field `{}` must name either a page and label, or a provenance pointer",
                    field.name
                ),
            }
        }
        for template in [&self.subject, &self.object] {
            for (name, property) in placeholders(template)? {
                let kind = kinds
                    .get(name.as_str())
                    .ok_or_else(|| anyhow::anyhow!("template names unknown field `{name}`"))?;
                if let Some(property) = property {
                    anyhow::ensure!(
                        properties(*kind).contains(&property.as_str()),
                        "{} field `{name}` has no property `{property}`",
                        kind.name()
                    );
                }
            }
        }
        let evidence = self
            .fields
            .iter()
            .find(|field| field.name == self.evidence_field)
            .ok_or_else(|| anyhow::anyhow!("evidence field `{}` is not declared", self.evidence_field))?;
        anyhow::ensure!(evidence.page.is_some(), "the evidence field must be found in the document text");
        Ok(())
    }

    pub fn uses_provenance(&self) -> bool {
        self.fields.iter().any(|field| field.provenance.is_some())
    }

    /// Maps one `document-text-v1` document. `provenance` is the acquisition
    /// record (`target-capture-v1`) when any field reads from it. Pure: no
    /// I/O, identity or persistence. A caller that writes facts must refuse
    /// the batch when `errors_total` is not zero.
    pub fn evaluate(&self, document: &Value, provenance: Option<&Value>, error_limit: usize) -> BlueprintEvaluation {
        let mut evaluation = BlueprintEvaluation::default();
        let error = |evaluation: &mut BlueprintEvaluation, field: &str, pointer: &str, problem: String| {
            evaluation.errors_total += 1;
            if evaluation.errors.len() < error_limit {
                evaluation.errors.push(MappingError {
                    row: None,
                    source_record: None,
                    field: field.into(),
                    pointer: pointer.into(),
                    problem,
                });
            }
        };
        let Some(text) = document.get("canonical_text").and_then(Value::as_str) else {
            error(&mut evaluation, "document", "/canonical_text", "is not document-text-v1 text".into());
            return evaluation;
        };
        let pages = match document_pages(document) {
            Ok(pages) => pages,
            Err(problem) => {
                error(&mut evaluation, "document", "/pages", problem);
                return evaluation;
            }
        };
        let source_sha256 = document.pointer("/source/sha256").and_then(Value::as_str).unwrap_or_default();
        if self.uses_provenance() {
            let described = provenance
                .and_then(|record| record.get("body_sha256"))
                .and_then(Value::as_str);
            if described.is_none_or(|digest| digest.is_empty() || digest != source_sha256) {
                error(
                    &mut evaluation,
                    "provenance",
                    "/body_sha256",
                    "is missing or does not describe this document's source".into(),
                );
                return evaluation;
            }
        }
        let chars: Vec<char> = text.chars().collect();
        evaluation.rows = 1;
        evaluation.matched = 1;
        let mut found = BTreeMap::new();
        for field in &self.fields {
            let outcome = match (&field.page, &field.label, &field.provenance) {
                (Some(page), Some(label), _) => {
                    document_field(&chars, &pages, *page, label, field.within.unwrap_or(DEFAULT_WITHIN), field.value)
                }
                (_, _, Some(pointer)) => provenance_field(provenance, pointer, field.after.as_deref(), field.value),
                _ => Err("is not configured".into()),
            };
            match outcome {
                Ok(value) => {
                    found.insert(field.name.clone(), value);
                }
                Err(problem) => {
                    let pointer = field.label.clone().or_else(|| field.provenance.clone()).unwrap_or_default();
                    error(&mut evaluation, &field.name, &pointer, problem);
                }
            }
        }
        if evaluation.errors_total > 0 {
            return evaluation;
        }
        let render = |template: &str| -> String {
            let mut output = String::new();
            let mut rest = template;
            while let Some(open) = rest.find('{') {
                let close = open + rest[open..].find('}').expect("validated template");
                output.push_str(&rest[..open]);
                let inner = &rest[open + 1..close];
                let (name, property) = inner.split_once('.').map_or((inner, None), |(n, p)| (n, Some(p)));
                output.push_str(&found[name].property(property));
                rest = &rest[close + 1..];
            }
            output.push_str(rest);
            output
        };
        let subject = render(&self.subject);
        let object = render(&self.object);
        let anchor = &found[&self.evidence_field];
        let mut fields = Map::new();
        for (name, value) in &found {
            fields.insert(name.clone(), value.describe());
        }
        let mut evidence = Map::new();
        if let Some(span) = &anchor.span {
            let page = &pages[span.page as usize - 1];
            evidence.insert("evidence_ref".into(), json!(page.evidence_ref));
            evidence.insert("page".into(), json!(span.page));
            evidence.insert("start".into(), json!(span.start));
            evidence.insert("end".into(), json!(span.end));
            evidence.insert("text".into(), json!(span.text));
            evidence.insert("label".into(), json!({"text": span.label, "start": span.label_start, "end": span.label_end}));
        }
        evidence.insert("document_id".into(), document.get("document_id").cloned().unwrap_or(Value::Null));
        evidence.insert("source_sha256".into(), json!(source_sha256));
        evidence.insert("fields".into(), Value::Object(fields));
        evaluation.facts.push(MappedFact {
            row: 0,
            source_record: "/canonical_text".into(),
            subject,
            predicate: self.predicate.clone(),
            object,
            evidence: Value::Object(evidence),
        });
        evaluation
    }
}

struct Page {
    start: usize,
    end: usize,
    evidence_ref: String,
}

fn document_pages(document: &Value) -> Result<Vec<Page>, String> {
    let pages = document
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| "is not a page map".to_owned())?;
    pages
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let number = |key: &str| page.get(key).and_then(Value::as_u64);
            match (number("page"), number("start"), number("end"), page.get("evidence_ref").and_then(Value::as_str)) {
                (Some(number), Some(start), Some(end), Some(evidence_ref))
                    if number == index as u64 + 1 && start <= end =>
                {
                    Ok(Page { start: start as usize, end: end as usize, evidence_ref: evidence_ref.into() })
                }
                _ => Err(format!("page {} is malformed", index + 1)),
            }
        })
        .collect()
}

struct Span {
    page: u32,
    start: usize,
    end: usize,
    text: String,
    label: String,
    label_start: usize,
    label_end: usize,
}

struct Found {
    kind: ValueKind,
    /// The canonical value: an amount, an ISO date, or digits.
    value: String,
    cents: Option<i64>,
    source: String,
    span: Option<Span>,
}

impl Found {
    fn property(&self, property: Option<&str>) -> String {
        match (self.kind, property) {
            (ValueKind::Money, None) => format!("USD {}", self.value),
            (ValueKind::Money, Some("amount")) | (ValueKind::Date, Some("iso")) => self.value.clone(),
            (ValueKind::Money, Some("cents")) => self.cents.unwrap_or_default().to_string(),
            (ValueKind::Money, Some("currency")) => "USD".into(),
            (_, Some("text")) => self.source.clone(),
            (_, _) => self.value.clone(),
        }
    }

    fn describe(&self) -> Value {
        let mut value = json!({"type": self.kind.name(), "value": self.value, "text": self.source});
        if let Some(cents) = self.cents {
            value["cents"] = json!(cents);
            value["currency"] = json!("USD");
        }
        if let Some(span) = &self.span {
            value["page"] = json!(span.page);
            value["start"] = json!(span.start);
            value["end"] = json!(span.end);
        } else {
            value["from"] = json!("provenance");
        }
        value
    }
}

fn boundary(chars: &[char], index: usize) -> bool {
    chars.get(index).is_none_or(|c| !c.is_alphanumeric())
}

/// Every place the label's words occur in order on `[start, end)`, separated
/// only by bounded whitespace, as code-point `(start, end)` pairs.
fn label_matches(chars: &[char], start: usize, end: usize, label: &str) -> Vec<(usize, usize)> {
    let words: Vec<Vec<char>> = label.split_whitespace().map(|word| word.chars().collect()).collect();
    let mut matches = Vec::new();
    'candidates: for begin in start..end {
        if begin > start && !boundary(chars, begin - 1) {
            continue;
        }
        let mut at = begin;
        for (index, word) in words.iter().enumerate() {
            if index > 0 {
                let gap = chars[at..end].iter().take_while(|c| c.is_whitespace()).count();
                if gap == 0 || gap > MAXIMUM_LABEL_GAP {
                    continue 'candidates;
                }
                at += gap;
            }
            if at + word.len() > end || chars[at..at + word.len()] != word[..] {
                continue 'candidates;
            }
            at += word.len();
        }
        if boundary(chars, at) {
            matches.push((begin, at));
        }
    }
    matches
}

fn document_field(
    chars: &[char],
    pages: &[Page],
    page: u32,
    label: &str,
    within: u32,
    kind: ValueKind,
) -> Result<Found, String> {
    let bounds = pages
        .get(page as usize - 1)
        .ok_or_else(|| format!("page {page} is not in this document ({} pages)", pages.len()))?;
    if bounds.end > chars.len() {
        return Err(format!("page {page} lies outside the document text"));
    }
    let matches = label_matches(chars, bounds.start, bounds.end, label);
    let (label_start, label_end) = match matches.as_slice() {
        [only] => *only,
        [] => return Err(format!("label is not on page {page}")),
        many => return Err(format!("label occurs {} times on page {page}; it must be unique", many.len())),
    };
    let window_end = (label_end + within as usize).min(bounds.end);
    let (start, end, value, cents) = scan(chars, label_end, window_end, kind)
        .ok_or_else(|| format!("no {} value within {within} characters after the label", kind.name()))?;
    Ok(Found {
        kind,
        value,
        cents,
        source: chars[start..end].iter().collect(),
        span: Some(Span {
            page,
            start,
            end,
            text: chars[start..end].iter().collect(),
            label: chars[label_start..label_end].iter().collect(),
            label_start,
            label_end,
        }),
    })
}

fn provenance_field(provenance: Option<&Value>, pointer: &str, after: Option<&str>, kind: ValueKind) -> Result<Found, String> {
    let text = provenance
        .and_then(|record| record.pointer(pointer))
        .and_then(Value::as_str)
        .ok_or_else(|| "is not text in the provenance record".to_owned())?;
    let chars: Vec<char> = text.chars().collect();
    let from = match after {
        None => 0,
        Some(marker) => {
            let marker: Vec<char> = marker.chars().collect();
            let positions: Vec<usize> = (0..chars.len().saturating_sub(marker.len() - 1))
                .filter(|&at| chars[at..at + marker.len()] == marker[..])
                .collect();
            match positions.as_slice() {
                [only] => only + marker.len(),
                [] => return Err("does not contain the `after` text".into()),
                _ => return Err("contains the `after` text more than once".into()),
            }
        }
    };
    let (start, end, value, cents) = match scan(&chars, from, chars.len(), kind) {
        Some(found) if after.is_none() || found.0 == from => found,
        _ => return Err(format!("has no {} value{}", kind.name(), if after.is_some() { " right after the `after` text" } else { "" })),
    };
    Ok(Found { kind, value, cents, source: chars[start..end].iter().collect(), span: None })
}

/// The first value of `kind` starting in `[from, to)`: (start, end, canonical, cents).
fn scan(chars: &[char], from: usize, to: usize, kind: ValueKind) -> Option<(usize, usize, String, Option<i64>)> {
    (from..to).find_map(|at| match kind {
        ValueKind::Money => money(chars, at, to),
        ValueKind::Date => date(chars, at, to),
        ValueKind::Digits => digits(chars, at, to),
    })
}

fn digit_run(chars: &[char], at: usize, to: usize) -> usize {
    chars[at..to].iter().take_while(|c| c.is_ascii_digit()).count()
}

fn digits(chars: &[char], at: usize, to: usize) -> Option<(usize, usize, String, Option<i64>)> {
    if at > 0 && chars[at - 1].is_ascii_digit() {
        return None;
    }
    let run = digit_run(chars, at, to);
    ((1..=20).contains(&run)).then(|| (at, at + run, chars[at..at + run].iter().collect(), None))
}

fn date(chars: &[char], at: usize, to: usize) -> Option<(usize, usize, String, Option<i64>)> {
    if at + 10 > to || (at > 0 && chars[at - 1].is_ascii_digit()) {
        return None;
    }
    let text: String = chars[at..at + 10].iter().collect();
    let bytes = text.as_bytes();
    let shape = bytes.len() == 10
        && bytes[2] == b'/'
        && bytes[5] == b'/'
        && [0, 1, 3, 4, 6, 7, 8, 9].iter().all(|&i| bytes[i].is_ascii_digit());
    if !shape || chars.get(at + 10).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let month: u32 = text[0..2].parse().ok()?;
    let day: u32 = text[3..5].parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day))
        .then(|| (at, at + 10, format!("{}-{}-{}", &text[6..10], &text[0..2], &text[3..5]), None))
}

fn money(chars: &[char], at: usize, to: usize) -> Option<(usize, usize, String, Option<i64>)> {
    if chars.get(at) != Some(&'$') {
        return None;
    }
    let gap = chars[at + 1..to].iter().take_while(|c| **c == ' ').count();
    if gap > MAXIMUM_MONEY_GAP {
        return None;
    }
    let mut cursor = at + 1 + gap;
    let mut whole = String::new();
    let first = digit_run(chars, cursor, to);
    if first == 0 {
        return None;
    }
    whole.extend(&chars[cursor..cursor + first]);
    cursor += first;
    // Thousands groups: only after a 1–3 digit lead, always three digits.
    while first <= 3 && chars.get(cursor) == Some(&',') && cursor + 4 <= to && digit_run(chars, cursor + 1, to) == 3 {
        whole.extend(&chars[cursor + 1..cursor + 4]);
        cursor += 4;
    }
    if chars.get(cursor) != Some(&'.') || cursor + 3 > to || digit_run(chars, cursor + 1, to) != 2 {
        return None;
    }
    if chars.get(cursor + 3).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let fraction: String = chars[cursor + 1..cursor + 3].iter().collect();
    let cents = whole.parse::<i64>().ok()?.checked_mul(100)?.checked_add(fraction.parse().ok()?)?;
    let significant = whole.trim_start_matches('0');
    let amount = format!("{}.{fraction}", if significant.is_empty() { "0" } else { significant });
    Some((at, cursor + 3, amount, Some(cents)))
}

/// Field names a mapping declares, for editors that offer them in templates.
pub fn declared_fields(mapping: &LabelMapping) -> BTreeSet<&str> {
    mapping.fields.iter().map(|field| field.name.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_text() -> (String, Value) {
        let page1 = "9   PERIOD          Month  Day  Year\n    COVERED     01/23/2026        THROUGH       02/21/2026\n";
        let page2 = "   CONTRIBUTION          5.      TOTAL POLITICAL CONTRIBUTIONS MAINTAINED AS OF THE LAST DAY OF THE\n   BALANCE                       REPORTING PERIOD          $           569,675.55\n   OUTSTANDING   6.  TOTAL PRINCIPAL  $   0.00\n";
        let text = format!("{page1}{page2}");
        let split = page1.chars().count();
        let total = text.chars().count();
        let document = json!({
            "canonical_text": text,
            "document_id": "document:sha256:ab",
            "source": {"sha256": "ab"},
            "pages": [
                {"page": 1, "start": 0, "end": split, "evidence_ref": "pdf:sha256:ab#page=1"},
                {"page": 2, "start": split, "end": total, "evidence_ref": "pdf:sha256:ab#page=2"}
            ]
        });
        (page2.to_owned(), document)
    }

    fn mapping() -> LabelMapping {
        serde_json::from_value(json!({
            "subject": "tec-filing:{filing_id}",
            "predicate": "reported_contribution_balance",
            "object": "{balance.currency}:{balance.cents}",
            "evidence_field": "balance",
            "fields": [
                {"name": "filing_id", "value": "digits", "provenance": "/final_url", "after": "ScrubbedReport_"},
                {"name": "period_start", "value": "date", "page": 1, "label": "COVERED", "within": 80},
                {"name": "period_end", "value": "date", "page": 1, "label": "THROUGH", "within": 80},
                {"name": "balance", "value": "money", "page": 2,
                 "label": "TOTAL POLITICAL CONTRIBUTIONS MAINTAINED AS OF THE LAST DAY", "within": 300}
            ]
        }))
        .unwrap()
    }

    fn capture() -> Value {
        json!({"final_url": "https://example.test/pdfs/ScrubbedReport_101040189.PDF", "body_sha256": "ab"})
    }

    #[test]
    fn a_label_rule_maps_the_balance_with_its_exact_span_and_context() {
        let mapping = mapping();
        mapping.validate().unwrap();
        let (_, document) = page_text();
        let evaluation = mapping.evaluate(&document, Some(&capture()), 10);
        assert!(evaluation.errors.is_empty(), "{:?}", evaluation.errors);
        let fact = &evaluation.facts[0];
        assert_eq!(fact.subject, "tec-filing:101040189");
        assert_eq!(fact.object, "USD:56967555");
        assert_eq!(fact.evidence["page"], 2);
        let text = document["canonical_text"].as_str().unwrap();
        let chars: Vec<char> = text.chars().collect();
        let (start, end) = (fact.evidence["start"].as_u64().unwrap() as usize, fact.evidence["end"].as_u64().unwrap() as usize);
        assert_eq!(chars[start..end].iter().collect::<String>(), "$           569,675.55");
        assert_eq!(fact.evidence["fields"]["period_start"]["value"], "2026-01-23");
        assert_eq!(fact.evidence["fields"]["period_end"]["value"], "2026-02-21");
        assert_eq!(fact.evidence["fields"]["balance"]["currency"], "USD");
        assert_eq!(fact.evidence["fields"]["balance"]["value"], "569675.55");
    }

    #[test]
    fn provenance_must_describe_this_document() {
        let (_, document) = page_text();
        let other = json!({"final_url": "https://example.test/ScrubbedReport_1.PDF", "body_sha256": "cd"});
        let evaluation = mapping().evaluate(&document, Some(&other), 10);
        assert!(evaluation.facts.is_empty());
        assert_eq!(evaluation.errors[0].field, "provenance");
        assert_eq!(mapping().evaluate(&document, None, 10).errors[0].field, "provenance");
    }

    #[test]
    fn missing_or_repeated_labels_and_absent_values_are_specific_errors() {
        let (_, document) = page_text();
        let mut missing = mapping();
        missing.fields[3].label = Some("TOTAL CASH ON HAND".into());
        let error = &missing.evaluate(&document, Some(&capture()), 10).errors[0];
        assert_eq!((error.field.as_str(), error.problem.as_str()), ("balance", "label is not on page 2"));
        let mut repeated = mapping();
        repeated.fields[3].label = Some("TOTAL".into());
        assert!(repeated.evaluate(&document, Some(&capture()), 10).errors[0].problem.contains("2 times"));
        let mut short = mapping();
        short.fields[3].within = Some(20);
        assert!(short.evaluate(&document, Some(&capture()), 10).errors[0].problem.contains("no money value within 20"));
    }

    #[test]
    fn money_dates_and_digits_are_bounded_shapes() {
        let chars: Vec<char> = "$ 1,234.56 $12.5 $1,23.00 $0.07 $ 9999.99".chars().collect();
        let all: Vec<_> = (0..chars.len()).filter_map(|at| money(&chars, at, chars.len())).map(|m| (m.2, m.3)).collect();
        assert_eq!(all, [("1234.56".into(), Some(123456)), ("0.07".into(), Some(7)), ("9999.99".into(), Some(999999))]);
        let dates: Vec<char> = "13/01/2026 02/21/2026 1/2/2026".chars().collect();
        assert_eq!(scan(&dates, 0, dates.len(), ValueKind::Date).map(|d| d.2), Some("2026-02-21".into()));
    }

    #[test]
    fn templates_and_fields_are_validated_as_data() {
        let mut unknown = mapping();
        unknown.object = "{total.cents}".into();
        assert!(unknown.validate().unwrap_err().to_string().contains("unknown field `total`"));
        let mut property = mapping();
        property.object = "{period_end.cents}".into();
        assert!(property.validate().unwrap_err().to_string().contains("no property `cents`"));
        let mut both = mapping();
        both.fields[0].page = Some(1);
        assert!(both.validate().is_err());
        assert_eq!(declared_fields(&mapping()).len(), 4);
    }
}
