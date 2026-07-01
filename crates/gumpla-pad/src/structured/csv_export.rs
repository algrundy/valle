use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use csv::{QuoteStyle, StringRecord, Writer};
use serde_json::json;

use crate::structured::{
    mapping::{FieldRef, TemplateSpec},
    rows::{EntityAliasRow, EntityRow, EntityTopicMembershipRow, FactRow},
    spec::{
        EntityDerivationSpec, FactDerivationSpec, FactEntitySide, InputFormatSpec, LookupSpec,
        StructuredSourceSpec,
    },
};

#[derive(Debug, Clone)]
pub struct StructuredCsvExportConfig {
    pub input_path: PathBuf,
    pub output_dir: PathBuf,
    pub batch_size: usize,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct StructuredCsvExportReport {
    pub source_id: String,
    pub rows_read: usize,
    pub entities_written: usize,
    pub aliases_written: usize,
    pub topic_memberships_written: usize,
    pub facts_written: usize,
}

#[derive(Debug, Clone, Default)]
struct DerivationContext {
    lookups: HashMap<String, LookupTable>,
}

impl DerivationContext {
    fn lookup_value(&self, table: &str, key: &str, value_field: &str) -> Option<String> {
        self.lookups.get(table)?.value(key, value_field)
    }
}

#[derive(Debug, Clone)]
struct LookupTable {
    headers: StringRecord,
    rows_by_key: HashMap<String, StringRecord>,
}

impl LookupTable {
    fn value(&self, key: &str, value_field: &str) -> Option<String> {
        let row = self.rows_by_key.get(key.trim())?;
        let index = self.headers.iter().position(|h| h == value_field)?;
        row.get(index).map(str::trim).map(str::to_string)
    }
}

/// Stream a configured structured source into Gumpla-normalized CSV files.
///
/// This intentionally mirrors the old neoteric broad export shape:
/// read row -> derive normalized emits -> write batched CSV outputs.
///
/// It does not talk to ClickHouse directly. The generated CSV files are the
/// handoff point for ClickHouse batch insert.
pub fn export_structured_source_to_csv(
    spec: &StructuredSourceSpec,
    cfg: StructuredCsvExportConfig,
) -> Result<StructuredCsvExportReport> {
    let mut sink = StructuredCsvSink::new(&cfg.output_dir)?;
    let ctx = DerivationContext {
        lookups: load_lookup_tables(spec, &cfg.input_path)?,
    };
    let mut reader = open_reader(&spec.input, &cfg.input_path)?;
    let headers = resolve_headers(&spec.input, &mut reader)?;

    let mut report = StructuredCsvExportReport {
        source_id: spec.source_id.clone(),
        ..Default::default()
    };

    let batch_size = cfg.batch_size.max(1);
    let mut batch = Vec::with_capacity(batch_size);

    for row in reader.records() {
        if let Some(limit) = cfg.limit {
            if report.rows_read >= limit {
                break;
            }
        }

        let row = row.with_context(|| format!("failed reading {}", cfg.input_path.display()))?;

        batch.push(row);
        report.rows_read += 1;

        if batch.len() >= batch_size {
            write_batch(spec, &ctx, &headers, &batch, &mut sink, &mut report)?;
            batch.clear();
        }
    }

    if !batch.is_empty() {
        write_batch(spec, &ctx, &headers, &batch, &mut sink, &mut report)?;
    }

    sink.flush()?;
    Ok(report)
}

fn write_batch(
    spec: &StructuredSourceSpec,
    ctx: &DerivationContext,
    headers: &StringRecord,
    rows: &[StringRecord],
    sink: &mut StructuredCsvSink,
    report: &mut StructuredCsvExportReport,
) -> Result<()> {
    for row in rows {
        let observed_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

        for entity_spec in &spec.entities {
            if let Some(entity) = derive_entity(spec, ctx, entity_spec, headers, row, &observed_at)?
            {
                report.entities_written += sink.write_entity(entity)? as usize;

                for alias in derive_aliases(spec, ctx, entity_spec, headers, row)? {
                    report.aliases_written += sink.write_alias(alias)? as usize;
                }

                for topic in &spec.topics {
                    if topic.entity_type == entity_spec.entity_type {
                        let entity_id = render_template(&entity_spec.entity_id, headers, row);
                        let membership_id = stable_id(&[
                            "topic_membership",
                            &entity_id,
                            &entity_spec.entity_type,
                            &topic.topic,
                            &spec.source_id,
                        ]);
                        let membership = EntityTopicMembershipRow {
                            membership_id,
                            entity_id,
                            entity_type: entity_spec.entity_type.clone(),
                            topic_id: topic.topic.clone(),
                            topic_type: "source_topic".to_string(),
                            confidence: topic.confidence.to_string(),
                            source_type: spec.source_kind.clone(),
                            source_id: spec.source_id.clone(),
                            observed_at: observed_at.to_string(),
                            properties_json: json!({"source_object_key": spec.artifact.object_key}).to_string(),
                        };
                        report.topic_memberships_written +=
                            sink.write_topic_membership(membership)? as usize;
                    }
                }
            }
        }

        for fact_spec in &spec.facts {
            if let Some(fact) = derive_fact(spec, ctx, fact_spec, headers, row, &observed_at)? {
                report.facts_written += sink.write_fact(fact)? as usize;
            }
        }
    }

    Ok(())
}

fn load_lookup_tables(
    spec: &StructuredSourceSpec,
    primary_input_path: &Path,
) -> Result<HashMap<String, LookupTable>> {
    let mut out = HashMap::new();

    for (name, lookup) in &spec.lookups {
        let path = resolve_lookup_path(primary_input_path, &lookup.file);
        let table = load_lookup_table(lookup, &path)
            .with_context(|| format!("failed loading lookup `{}` from {}", name, path.display()))?;
        out.insert(name.clone(), table);
    }

    Ok(out)
}

fn resolve_lookup_path(primary_input_path: &Path, lookup_file: &str) -> PathBuf {
    let path = PathBuf::from(lookup_file);
    if path.is_absolute() {
        return path;
    }

    primary_input_path
        .parent()
        .map(|parent| parent.join(path.clone()))
        .unwrap_or(path)
}

fn load_lookup_table(spec: &LookupSpec, path: &Path) -> Result<LookupTable> {
    let input = spec.input_format();
    let mut reader = open_reader(&input, path)?;
    let headers = resolve_headers(&input, &mut reader)?;
    let key_index = headers
        .iter()
        .position(|h| h == spec.key.as_str())
        .ok_or_else(|| anyhow!("lookup key `{}` is not present in columns", spec.key))?;

    let mut rows_by_key = HashMap::new();

    for row in reader.records() {
        let row = row.with_context(|| format!("failed reading lookup {}", path.display()))?;
        let Some(key) = row.get(key_index).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let key = key.to_string();

        // First row wins. That keeps duplicate lookup keys deterministic for a
        // stable input order and avoids accidental churn from later duplicates.
        rows_by_key.entry(key).or_insert(row);
    }

    Ok(LookupTable {
        headers,
        rows_by_key,
    })
}

struct StructuredCsvSink {
    entity_writer: Writer<File>,
    alias_writer: Writer<File>,
    topic_writer: Writer<File>,
    fact_writer: Writer<File>,
    seen_entities: HashSet<String>,
    seen_aliases: HashSet<String>,
    seen_topics: HashSet<String>,
    seen_facts: HashSet<String>,
}

impl StructuredCsvSink {
    fn new(out_dir: &Path) -> Result<Self> {
        if out_dir.exists() {
            fs::remove_dir_all(out_dir)
                .with_context(|| format!("failed to clear {}", out_dir.display()))?;
        }
        fs::create_dir_all(out_dir)?;

        let make_writer = |name: &str| -> Result<Writer<File>> {
            let file = File::create(out_dir.join(name))?;
            Ok(csv::WriterBuilder::new()
                .has_headers(false)
                .quote_style(QuoteStyle::Necessary)
                .from_writer(file))
        };

        let mut entity_writer = make_writer("entities.csv")?;
        entity_writer.write_record(EntityRow::header())?;

        let mut alias_writer = make_writer("entity_aliases.csv")?;
        alias_writer.write_record(EntityAliasRow::header())?;

        let mut topic_writer = make_writer("entity_topic_memberships.csv")?;
        topic_writer.write_record(EntityTopicMembershipRow::header())?;

        let mut fact_writer = make_writer("facts.csv")?;
        fact_writer.write_record(FactRow::header())?;

        Ok(Self {
            entity_writer,
            alias_writer,
            topic_writer,
            fact_writer,
            seen_entities: HashSet::new(),
            seen_aliases: HashSet::new(),
            seen_topics: HashSet::new(),
            seen_facts: HashSet::new(),
        })
    }

    fn write_entity(&mut self, row: EntityRow) -> Result<bool> {
        if !self.seen_entities.insert(row.entity_id.clone()) {
            return Ok(false);
        }
        self.entity_writer.serialize(row)?;
        Ok(true)
    }

    fn write_alias(&mut self, row: EntityAliasRow) -> Result<bool> {
        let key = format!("{}\x1f{}", row.entity_id, row.normalized_alias);
        if !self.seen_aliases.insert(key) {
            return Ok(false);
        }
        self.alias_writer.serialize(row)?;
        Ok(true)
    }

    fn write_topic_membership(&mut self, row: EntityTopicMembershipRow) -> Result<bool> {
        let key = format!("{}\x1f{}", row.topic_id, row.entity_id);
        if !self.seen_topics.insert(key) {
            return Ok(false);
        }
        self.topic_writer.serialize(row)?;
        Ok(true)
    }

    fn write_fact(&mut self, row: FactRow) -> Result<bool> {
        if !self.seen_facts.insert(row.fact_id.clone()) {
            return Ok(false);
        }
        self.fact_writer.serialize(row)?;
        Ok(true)
    }

    fn flush(&mut self) -> Result<()> {
        self.entity_writer.flush()?;
        self.alias_writer.flush()?;
        self.topic_writer.flush()?;
        self.fact_writer.flush()?;
        Ok(())
    }
}

trait HeaderRow {
    fn header() -> &'static [&'static str];
}

impl HeaderRow for EntityRow {
    fn header() -> &'static [&'static str] {
        &[
            "entity_id",
            "entity_type",
            "canonical_name",
            "artifact_id",
            "source_kind",
            "source_id",
            "external_id",
            "confidence",
            "observed_at",
            "properties_json",
        ]
    }
}

impl HeaderRow for EntityAliasRow {
    fn header() -> &'static [&'static str] {
        &[
            "alias_id",
            "entity_id",
            "entity_type",
            "alias",
            "normalized_alias",
            "alias_type",
            "source_type",
            "source_id",
            "confidence",
            "observed_at",
            "properties_json",
        ]
    }
}

impl HeaderRow for EntityTopicMembershipRow {
    fn header() -> &'static [&'static str] {
        &[
            "membership_id",
            "entity_id",
            "entity_type",
            "topic_id",
            "topic_type",
            "confidence",
            "source_type",
            "source_id",
            "observed_at",
            "properties_json",
        ]
    }
}

impl HeaderRow for FactRow {
    fn header() -> &'static [&'static str] {
        &[
            "fact_id",
            "fact_type",
            "artifact_id",
            "subject_type",
            "subject_id",
            "predicate",
            "object_type",
            "object_id",
            "value_string",
            "value_number",
            "value_unit",
            "value_date",
            "confidence",
            "source_kind",
            "source_id",
            "evidence_ref",
            "observed_at",
            "properties_json",
        ]
    }
}

fn open_reader(input: &InputFormatSpec, path: &Path) -> Result<csv::Reader<File>> {
    let mut builder = csv::ReaderBuilder::new();
    builder.flexible(false);

    match input {
        InputFormatSpec::Delimited {
            delimiter,
            has_headers,
            ..
        } => {
            builder.delimiter(char_to_delimiter(*delimiter)?);
            builder.has_headers(*has_headers);
        }
        InputFormatSpec::Csv { has_headers, .. } => {
            builder.delimiter(b',');
            builder.has_headers(*has_headers);
        }
        InputFormatSpec::Jsonl => {
            return Err(anyhow!("jsonl structured export not implemented yet"));
        }
    }

    Ok(builder.from_path(path)?)
}

fn resolve_headers(
    input: &InputFormatSpec,
    reader: &mut csv::Reader<File>,
) -> Result<StringRecord> {
    match input {
        InputFormatSpec::Delimited {
            has_headers: true, ..
        }
        | InputFormatSpec::Csv {
            has_headers: true, ..
        } => Ok(reader.headers()?.clone()),
        InputFormatSpec::Delimited { columns, .. } | InputFormatSpec::Csv { columns, .. } => {
            Ok(StringRecord::from(columns.clone()))
        }
        InputFormatSpec::Jsonl => Ok(StringRecord::new()),
    }
}

fn derive_entity(
    spec: &StructuredSourceSpec,
    ctx: &DerivationContext,
    entity: &EntityDerivationSpec,
    headers: &StringRecord,
    row: &StringRecord,
    observed_at: &str,
) -> Result<Option<EntityRow>> {
    let entity_id = render_template(&entity.entity_id, headers, row);
    let canonical_name = field_value(&entity.canonical_name, headers, row, ctx).unwrap_or_default();

    if entity_id.trim().is_empty() || canonical_name.trim().is_empty() {
        return Ok(None);
    }

    let external_id = entity
        .external_id
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .unwrap_or_default();

    let artifact_id = render_artifact_id(spec, headers, row);

    let properties_json = json!({
        "source_object_key": spec.artifact.object_key,
        "big": spec.artifact.big,
    })
    .to_string();

    Ok(Some(EntityRow {
        entity_id,
        entity_type: entity.entity_type.clone(),
        canonical_name,
        artifact_id,
        source_kind: spec.source_kind.clone(),
        source_id: spec.source_id.clone(),
        external_id,
        confidence: "1.0".to_string(),
        observed_at: observed_at.to_string(),
        properties_json,
    }))
}

fn render_artifact_id(
    spec: &StructuredSourceSpec,
    headers: &StringRecord,
    row: &StringRecord,
) -> String {
    let _ = (headers, row);
    spec.artifact.object_key.clone()
}

fn derive_aliases(
    spec: &StructuredSourceSpec,
    ctx: &DerivationContext,
    entity: &EntityDerivationSpec,
    headers: &StringRecord,
    row: &StringRecord,
) -> Result<Vec<EntityAliasRow>> {
    let entity_id = render_template(&entity.entity_id, headers, row);
    let mut out = Vec::new();

    for alias_ref in &entity.aliases {
        if let Some(alias) = field_value(alias_ref, headers, row, ctx) {
            let alias = alias.trim().to_string();
            if alias.is_empty() {
                continue;
            }
            let normalized_alias = normalize_alias(&alias);
            let alias_id = stable_id(&[
                "alias",
                &entity_id,
                &entity.entity_type,
                &normalized_alias,
                &spec.source_id,
            ]);
            out.push(EntityAliasRow {
                alias_id,
                entity_id: entity_id.clone(),
                entity_type: entity.entity_type.clone(),
                alias,
                normalized_alias,
                alias_type: "legal_or_reported_name".to_string(),
                source_type: spec.source_kind.clone(),
                source_id: spec.source_id.clone(),
                confidence: "1.0".to_string(),
                observed_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                properties_json: json!({"source_object_key": spec.artifact.object_key}).to_string(),
            });
        }
    }

    Ok(out)
}

fn derive_fact(
    spec: &StructuredSourceSpec,
    ctx: &DerivationContext,
    fact: &FactDerivationSpec,
    headers: &StringRecord,
    row: &StringRecord,
    observed_at: &str,
) -> Result<Option<FactRow>> {
    let subject_id = render_template(&fact.subject.entity_id, headers, row);
    let object_id = render_template(&fact.object.entity_id, headers, row);

    if subject_id.is_empty() || object_id.is_empty() {
        return Ok(None);
    }

    let value_string = fact
        .value_string
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .or_else(|| fact.value_string_literal.clone())
        .unwrap_or_default();

    let value_number = fact
        .value_number
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .unwrap_or_default();

    let value_unit = fact
        .value_unit
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .unwrap_or_default();

    let value_date = fact
        .value_date
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .unwrap_or_default()
        .to_string();

    let fact_id = fact
        .fact_id
        .as_ref()
        .map(|template| render_template(template, headers, row))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            stable_fact_id(
                spec,
                fact,
                &subject_id,
                &object_id,
                &value_string,
                &value_number,
                &value_unit,
                &value_date,
            )
        });

    let properties_json = json!({
        "source_object_key": spec.artifact.object_key,
        "subject_label": label_value(&fact.subject, headers, row, ctx),
        "object_label": label_value(&fact.object, headers, row, ctx),
    })
    .to_string();

    Ok(Some(FactRow {
        fact_id,
        fact_type: fact.fact_type.clone(),
        artifact_id: render_artifact_id(spec, headers, row),
        subject_type: fact.subject.entity_type.clone(),
        subject_id,
        predicate: fact.predicate.clone(),
        object_type: fact.object.entity_type.clone(),
        object_id,
        value_string,
        value_number,
        value_unit,
        value_date,
        confidence: fact.confidence.to_string(),
        source_kind: spec.source_kind.clone(),
        source_id: spec.source_id.clone(),
        evidence_ref: spec.artifact.object_key.clone(),
        observed_at: observed_at.to_string(),
        properties_json,
    }))
}

fn label_value(
    side: &FactEntitySide,
    headers: &StringRecord,
    row: &StringRecord,
    ctx: &DerivationContext,
) -> String {
    side.label
        .as_ref()
        .and_then(|field| field_value(field, headers, row, ctx))
        .unwrap_or_default()
}

fn field_value(
    field: &FieldRef,
    headers: &StringRecord,
    row: &StringRecord,
    ctx: &DerivationContext,
) -> Option<String> {
    if let Some(local_field) = &field.field {
        return local_field_value(local_field, headers, row);
    }

    let lookup = field.lookup.as_ref()?;
    let key = local_field_value(&lookup.key_field, headers, row)?;
    ctx.lookup_value(&lookup.table, &key, &lookup.value_field)
}

fn local_field_value(field: &str, headers: &StringRecord, row: &StringRecord) -> Option<String> {
    let index = headers.iter().position(|h| h == field)?;
    row.get(index).map(str::trim).map(str::to_string)
}

fn render_template(template: &TemplateSpec, headers: &StringRecord, row: &StringRecord) -> String {
    let mut out = template.template.clone();

    for header in headers.iter() {
        let needle = format!("{{{header}}}");
        if out.contains(&needle) {
            let value = local_field_value(header, headers, row).unwrap_or_default();
            out = out.replace(&needle, value.trim());
        }
    }

    out
}

fn stable_id(parts: &[&str]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update(b"");
    }
    hasher.finalize().to_hex().to_string()
}

fn stable_fact_id(
    spec: &StructuredSourceSpec,
    fact: &FactDerivationSpec,
    subject_id: &str,
    object_id: &str,
    value_string: &str,
    value_float: &str,
    value_unit: &str,
    event_time: &str,
) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in [
        spec.source_id.as_str(),
        fact.fact_type.as_str(),
        subject_id,
        fact.predicate.as_str(),
        object_id,
        value_string,
        value_float,
        value_unit,
        event_time,
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\x1f");
    }
    hasher.finalize().to_hex().to_string()
}

fn normalize_alias(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn char_to_delimiter(c: char) -> Result<u8> {
    if c.len_utf8() != 1 {
        return Err(anyhow!(
            "CSV delimiter must be a single-byte ASCII character"
        ));
    }
    Ok(c as u8)
}
