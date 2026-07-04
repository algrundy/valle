use crate::model::*;
use crate::plan::PlanInstruction;
use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashSet};

/// One structured source row. gumpla-pad can back this with CSV, MinIO, ClickHouse
/// staging, or a tiny fixture reader. gumlang only needs named string fields.
pub type SourceRow = BTreeMap<String, String>;

/// Bound evidence rows for one candidate fact.
/// Key is gumlang source alias: num, sub, tag, etc.
pub type BoundRows = BTreeMap<String, SourceRow>;

/// Physical source access lives outside gumlang.
/// gumpla-pad implements this using source registry metadata + CSV readers.
pub trait SourceProvider {
    /// Stream the driver source for fact emission.
    fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>>;

    /// Lookup rows in a non-driver source. A first implementation can build a
    /// HashMap index; a later implementation can delegate to ClickHouse/staging.
    fn lookup_source(&mut self, alias: &str, field: &str, value: &str) -> Result<Vec<SourceRow>>;
}

/// Output sink lives outside gumlang.
/// gumpla-pad implements this by writing the single canonical fact-ledger CSV.
pub trait FactSink {
    fn emit_fact(&mut self, fact: FactRecord) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntityRef {
    pub entity_type: String,
    pub entity_id: String,
    pub display: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FactRecord {
    pub fact_family: String,
    pub fact_name: String,
    pub subject: Option<EntityRef>,
    pub predicate: String,
    pub object: Option<EntityRef>,
    pub values: BTreeMap<String, String>,
    pub props: BTreeMap<String, String>,
    pub provenance: Vec<String>,
    pub flags: Vec<String>,
    pub confidence: f32,
}

/// Backwards-friendly alias while the rest of the workspace catches up.
pub type FactInstance = FactRecord;

/// Minimal fact-bound executor.
///
/// This is the important shift away from the old pad engine:
/// joins bind evidence rows for a fact instance, they do not produce an enriched TSV.
pub struct FactExecutor;

impl FactExecutor {
    pub fn execute_program<P, S>(
        program: &Program,
        sources: &mut P,
        sink: &mut S,
    ) -> Result<RunStats>
    where
        P: SourceProvider,
        S: FactSink,
    {
        let mut stats = RunStats::default();
        for fact in &program.facts {
            let fact_stats = Self::execute_fact(program, fact, sources, sink)?;
            stats.driver_rows += fact_stats.driver_rows;
            stats.bound_rows += fact_stats.bound_rows;
            stats.facts_emitted += fact_stats.facts_emitted;
            stats.entities_emitted += fact_stats.entities_emitted;
        }
        Ok(stats)
    }

    pub fn execute_fact<P, S>(
        program: &Program,
        fact: &FactDecl,
        sources: &mut P,
        sink: &mut S,
    ) -> Result<RunStats>
    where
        P: SourceProvider,
        S: FactSink,
    {
        let source_aliases = program
            .sources
            .iter()
            .map(|s| s.alias.as_str())
            .collect::<HashSet<_>>();
        let driver = infer_driver_source(fact, &source_aliases)?;
        let driver_rows = sources.scan_source(&driver)?;

        let mut stats = RunStats::default();
        stats.driver_rows = driver_rows.len() as u64;

        for row in driver_rows {
            let mut bound = BoundRows::new();
            bound.insert(driver.clone(), row);
            let bindings = resolve_bindings(fact, sources, vec![bound])?;

            for bound in bindings {
                stats.bound_rows += 1;
                let instance = build_fact_instance(fact, &bound)?;
                sink.emit_fact(instance)?;
                stats.facts_emitted += 1;
            }
        }

        Ok(stats)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RunStats {
    pub driver_rows: u64,
    pub bound_rows: u64,
    pub facts_emitted: u64,
    pub entities_emitted: u64,
}

fn infer_driver_source(fact: &FactDecl, source_aliases: &HashSet<&str>) -> Result<String> {
    // Backward compatibility: if an older parser/program provided a driver, prefer it.
    if let Some(driver) = fact.driver.as_ref() {
        if source_aliases.contains(driver.as_str()) {
            return Ok(driver.clone());
        }
        return Err(anyhow!(
            "fact `{}` declares unknown driver source `{driver}`",
            fact.family_name
        ));
    }

    // Otherwise choose the source that appears most often in assignments/joins.
    let mut counts = BTreeMap::<String, usize>::new();
    for a in fact.assignments() {
        for r in a.value.refs() {
            *counts.entry(r.source).or_default() += 2;
        }
    }
    for j in fact.joins() {
        *counts.entry(j.left.source.clone()).or_default() += 1;
        *counts.entry(j.right.source.clone()).or_default() += 1;
    }

    counts
        .into_iter()
        .filter(|(alias, _)| source_aliases.contains(alias.as_str()))
        .max_by_key(|(_, count)| *count)
        .map(|(alias, _)| alias)
        .ok_or_else(|| {
            anyhow!(
                "could not infer driver source for fact `{}`",
                fact.family_name
            )
        })
}

fn resolve_bindings<P: SourceProvider>(
    fact: &FactDecl,
    sources: &mut P,
    mut candidates: Vec<BoundRows>,
) -> Result<Vec<BoundRows>> {
    let joins = fact.joins().cloned().collect::<Vec<_>>();
    let mut changed = true;

    while changed {
        changed = false;
        let mut next_candidates = Vec::new();

        for candidate in candidates.into_iter() {
            let mut expanded_any = false;

            for join in &joins {
                let left_bound = candidate.get(&join.left.source);
                let right_bound = candidate.get(&join.right.source);

                match (left_bound, right_bound) {
                    (Some(left), Some(right)) => {
                        if field(left, &join.left.field) == field(right, &join.right.field) {
                            continue;
                        }
                        expanded_any = true;
                        // Drop impossible binding.
                        break;
                    }
                    (Some(left), None) => {
                        let Some(value) = field(left, &join.left.field) else {
                            continue;
                        };
                        let matches =
                            sources.lookup_source(&join.right.source, &join.right.field, value)?;
                        for m in matches {
                            let mut c = candidate.clone();
                            c.insert(join.right.source.clone(), m);
                            next_candidates.push(c);
                        }
                        expanded_any = true;
                        changed = true;
                        break;
                    }
                    (None, Some(right)) => {
                        let Some(value) = field(right, &join.right.field) else {
                            continue;
                        };
                        let matches =
                            sources.lookup_source(&join.left.source, &join.left.field, value)?;
                        for m in matches {
                            let mut c = candidate.clone();
                            c.insert(join.left.source.clone(), m);
                            next_candidates.push(c);
                        }
                        expanded_any = true;
                        changed = true;
                        break;
                    }
                    (None, None) => continue,
                }
            }

            if !expanded_any {
                next_candidates.push(candidate);
            }
        }

        candidates = next_candidates;
    }

    // Final pass: all joins must be satisfied.
    Ok(candidates
        .into_iter()
        .filter(|c| joins.iter().all(|j| join_satisfied(c, j)))
        .collect())
}

fn join_satisfied(bound: &BoundRows, join: &Join) -> bool {
    let Some(left) = bound.get(&join.left.source) else {
        return false;
    };
    let Some(right) = bound.get(&join.right.source) else {
        return false;
    };
    field(left, &join.left.field) == field(right, &join.right.field)
}

fn build_fact_instance(fact: &FactDecl, bound: &BoundRows) -> Result<FactInstance> {
    let mut subject = None;
    let mut object = None;
    let mut confidence = 1.0;
    let mut predicate = String::new();
    let mut values = BTreeMap::new();
    let mut props = BTreeMap::new();
    let mut provenance = Vec::new();

    for assignment in fact.assignments() {
        match assignment.key.as_str() {
            "subject" => {
                subject = Some(entity_from_assignment("subject", &assignment.value, bound)?)
            }
            "object" => object = Some(entity_from_assignment("object", &assignment.value, bound)?),
            "predicate" => predicate = eval_value(&assignment.value, bound)?.expect("no predicate"),
            "props" | "context" => {
                props.extend(eval_props(&assignment.value, bound)?);
            }
            "confidence" => {
                if let Some(v) = eval_value(&assignment.value, bound)? {
                    confidence = v.parse::<f32>()?;
                }
            }
            "provenance" => provenance = eval_array_or_single(&assignment.value, bound)?,
            key => {
                if let Some(value) = eval_value(&assignment.value, bound)? {
                    values.insert(key.to_string(), value);
                }
            }
        }
    }

    let facthood = fact_family(&fact.family_name.clone());

    Ok(FactRecord {
        fact_family: facthood.0,
        fact_name: facthood.1,
        subject,
        predicate,
        object,
        values,
        props,
        provenance,
        flags: fact
            .flags()
            .map(|f| format!("{} {}", f.field, f.predicate.raw))
            .collect(),
        confidence,
    })
}

fn entity_from_assignment(_role: &str, value: &ValueExpr, bound: &BoundRows) -> Result<EntityRef> {
    let raw = value.raw.trim();
    let mut parts = raw.split_whitespace();
    let entity_type = parts
        .next()
        .unwrap_or("entity")
        .trim_matches('"')
        .to_string();
    let rest = raw[entity_type.len()..].trim();

    let entity_id = if let Some(template) = first_quoted(rest) {
        render_template(&template, bound)
    } else if let Some(first_ref) = value
        .refs()
        .into_iter()
        .find(|r| r.sigil == '@' || r.sigil == '$')
    {
        let resolved = eval_ref(&first_ref, bound)?.unwrap_or_default();
        format!("{}:{}", entity_type, resolved)
    } else {
        eval_value(value, bound)?.unwrap_or_else(|| raw.to_string())
    };

    let canonical_name = value
        .refs()
        .into_iter()
        .filter(|r| r.sigil == '@' || r.sigil == '$')
        .nth(1)
        .and_then(|r| eval_ref(&r, bound).ok().flatten());

    Ok(EntityRef {
        entity_type,
        entity_id,
        display: canonical_name,
    })
}

fn fact_family(fact_type: &str) -> (String, String) {
    fact_type
        .split_once('.')
        .map(|(family, name)| (family.to_string(), name.to_string()))
        .unwrap_or(("general".to_string(), "multi".to_string()))
}

fn eval_props(value: &ValueExpr, bound: &BoundRows) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();

    if value.kind == "array" {
        for (idx, item) in value.items.iter().enumerate() {
            let key = prop_key(item).unwrap_or_else(|| format!("prop{}", idx));
            if let Some(value) = eval_value(item, bound)? {
                out.insert(key, value);
            }
        }
        return Ok(out);
    }

    let key = prop_key(value).unwrap_or_else(|| "value".to_string());
    if let Some(value) = eval_value(value, bound)? {
        out.insert(key, value);
    }
    Ok(out)
}

fn prop_key(value: &ValueExpr) -> Option<String> {
    // Current gumlang shorthand:
    //   props: [$num{qtrs}, $num{segments}, $num{coreg}]
    // lowers to:
    //   { "qtrs": "...", "segments": "...", "coreg": "..." }
    //
    // For typed fields, keep the field name as the prop key as well.
    if matches!(value.kind.as_str(), "field" | "typed") {
        return value.field.clone();
    }

    // Source calls and classifier outputs can still be useful as props.
    // Use their path as a stable readable key: classify.sentiment, ner.org, etc.
    if matches!(value.kind.as_str(), "call" | "classify") && !value.path.is_empty() {
        return Some(value.path.join("."));
    }

    None
}

fn eval_array_or_single(value: &ValueExpr, bound: &BoundRows) -> Result<Vec<String>> {
    if value.kind == "array" {
        let mut out = Vec::new();
        for item in &value.items {
            if let Some(value) = eval_value(item, bound)? {
                out.push(value);
            }
        }
        Ok(out)
    } else {
        Ok(eval_value(value, bound)?.into_iter().collect())
    }
}

fn eval_value(value: &ValueExpr, bound: &BoundRows) -> Result<Option<String>> {
    match value.kind.as_str() {
        "field" | "typed" => {
            let source = value
                .source
                .as_deref()
                .ok_or_else(|| anyhow!("field missing source"))?;
            let field_name = value
                .field
                .as_deref()
                .ok_or_else(|| anyhow!("field missing name"))?;
            Ok(bound
                .get(source)
                .and_then(|r| field(r, field_name))
                .map(str::to_string))
        }
        "source_ref" => Ok(value.source.clone()),
        "array" => Ok(Some(eval_array_or_single(value, bound)?.join("|"))),
        "compound" => Ok(Some(render_template_like_raw(value, bound)?)),
        "literal" => Ok(Some(value.raw.trim_matches('"').to_string())),
        "call" | "classify" => Ok(Some(value.raw.clone())),
        _ => Ok(Some(value.raw.clone())),
    }
}

fn eval_ref(reference: &RefUse, bound: &BoundRows) -> Result<Option<String>> {
    match reference.sigil {
        '@' | '$' => {
            let Some(field_name) = reference.field.as_deref() else {
                return Ok(Some(reference.source.clone()));
            };
            Ok(bound
                .get(&reference.source)
                .and_then(|r| field(r, field_name))
                .map(str::to_string))
        }
        '~' => Ok(Some(format!(
            "~{}({})",
            reference.source,
            reference.path.join(".")
        ))),
        _ => Ok(None),
    }
}

fn render_template_like_raw(value: &ValueExpr, bound: &BoundRows) -> Result<String> {
    // Best effort for forms like: company "sec_company:{$sub{cik}}" $sub{name}
    // If there is a quoted template, prefer it. Otherwise replace refs in-place.
    if let Some(template) = first_quoted(&value.raw) {
        return Ok(render_template(&template, bound));
    }

    let mut out = value.raw.clone();
    for r in value.refs() {
        if let Some(resolved) = eval_ref(&r, bound)? {
            let needle = if let Some(field) = &r.field {
                if r.sigil == '$' {
                    format!("${}{{{}}}", r.source, field)
                } else {
                    format!("@{}({})", r.source, field)
                }
            } else if r.sigil == '$' {
                format!("${}", r.source)
            } else {
                format!("@{}", r.source)
            };
            out = out.replace(&needle, &resolved);
        }
    }
    Ok(out)
}

fn render_template(template: &str, bound: &BoundRows) -> String {
    // Preferred syntax inside templates: `{$sub{cik}}`.
    // Also supports old `{sub.cik}` templates during migration.
    let mut out = String::new();
    let mut i = 0usize;
    let bytes = template.as_bytes();

    while i < bytes.len() {
        if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'$' {
            let start = i + 2;
            let Some(open_rel) = template[start..].find('{') else {
                out.push(bytes[i] as char);
                i += 1;
                continue;
            };
            let source = &template[start..start + open_rel];
            let field_start = start + open_rel + 1;
            let Some(close_inner_rel) = template[field_start..].find('}') else {
                out.push(bytes[i] as char);
                i += 1;
                continue;
            };
            let field_name = &template[field_start..field_start + close_inner_rel];
            let outer_close = field_start + close_inner_rel + 1;
            if template[outer_close..].starts_with('}') {
                if let Some(value) = bound.get(source).and_then(|row| field(row, field_name)) {
                    out.push_str(value);
                }
                i = outer_close + 1;
                continue;
            }
        }

        if bytes[i] == b'{' {
            if let Some(close_rel) = template[i + 1..].find('}') {
                let key = &template[i + 1..i + 1 + close_rel];
                if let Some((source, field_name)) = key.split_once('.') {
                    if let Some(value) = bound.get(source).and_then(|row| field(row, field_name)) {
                        out.push_str(value);
                    }
                    i = i + 1 + close_rel + 1;
                    continue;
                }
            }
        }

        out.push(bytes[i] as char);
        i += 1;
    }

    out
}

fn first_quoted(input: &str) -> Option<String> {
    let start = input.find('"')?;
    let tail = &input[start + 1..];
    let end = tail.find('"')?;
    Some(tail[..end].to_string())
}

fn field<'a>(row: &'a SourceRow, name: &str) -> Option<&'a str> {
    row.get(name).map(String::as_str)
}

/// Runtime execution hook for compiled gumlang instruction records.
pub trait InstructionExecutor {
    fn execute_instruction(&mut self, instruction: &PlanInstruction) -> Result<()>;
}

pub fn execute_instructions<E: InstructionExecutor>(
    instructions: &[PlanInstruction],
    executor: &mut E,
) -> Result<()> {
    for instruction in instructions {
        executor.execute_instruction(instruction)?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct LoggingExecutor {
    pub events: Vec<String>,
}

impl InstructionExecutor for LoggingExecutor {
    fn execute_instruction(&mut self, instruction: &PlanInstruction) -> Result<()> {
        let event = match instruction.op.as_str() {
            "resolve_source" => instruction
                .source
                .as_ref()
                .map(|s| {
                    format!(
                        "resolve_source kind={} alias={} locator={}",
                        s.kind, s.alias, s.locator
                    )
                })
                .unwrap_or_else(|| "resolve_source <missing>".to_string()),
            "begin_fact" => format!("begin_fact {}", instruction.fact.as_deref().unwrap_or("")),
            "driver" => format!("driver @{}", instruction.key.as_deref().unwrap_or("")),
            "join" => instruction
                .join
                .as_ref()
                .map(|j| format!("join {} == {}", j.left.raw, j.right.raw))
                .unwrap_or_else(|| "join <missing>".to_string()),
            "assign" => format!(
                "assign {} := {}",
                instruction.key.as_deref().unwrap_or(""),
                instruction
                    .value
                    .as_ref()
                    .map(|v| v.raw.as_str())
                    .unwrap_or("")
            ),
            "flag" => instruction
                .flag
                .as_ref()
                .map(|f| format!("flag {} {}", f.field, f.predicate.raw))
                .unwrap_or_else(|| "flag <missing>".to_string()),
            "gazetteer" => instruction
                .gazetteer
                .as_ref()
                .map(|g| format!("gazetteer {} weight={}", g.path, g.confidence))
                .unwrap_or_else(|| "gazetteer <missing>".to_string()),
            "emit_fact" => format!("emit_fact {}", instruction.fact.as_deref().unwrap_or("")),
            other => other.to_string(),
        };
        self.events.push(event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_program;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemorySources {
        rows: HashMap<String, Vec<SourceRow>>,
    }

    impl SourceProvider for MemorySources {
        fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
            Ok(self.rows.get(alias).cloned().unwrap_or_default())
        }

        fn lookup_source(
            &mut self,
            alias: &str,
            field: &str,
            value: &str,
        ) -> Result<Vec<SourceRow>> {
            Ok(self
                .rows
                .get(alias)
                .into_iter()
                .flatten()
                .filter(|row| row.get(field).map(String::as_str) == Some(value))
                .cloned()
                .collect())
        }
    }

    #[derive(Default)]
    struct MemorySink {
        facts: Vec<FactRecord>,
    }

    impl FactSink for MemorySink {
        fn emit_fact(&mut self, fact: FactRecord) -> Result<()> {
            self.facts.push(fact);
            Ok(())
        }
    }

    fn row(xs: &[(&str, &str)]) -> SourceRow {
        xs.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn executes_fact_bound_join_without_enriched_tsv() {
        let src = r#"
            #{num}[num.tsv]
            #{sub}[sub.tsv]
            #{tag}[tag.tsv]
            fact measurement.sec_reported {
                subject: company "sec_company:{$sub{cik}}" $sub{name}
                predicate: reported
                object: financial_concept "sec_concept:{$num{tag}}:{$num{version}}" $tag{tlabel}
                value_number: $num{value}
                value_unit: $num{uom}
                value_date: $num{ddate}
                props: [$num{qtrs}, $num{segments}, $num{coreg}]
                provenance: [$num, $sub, $tag]
                $num{adsh} == $sub{adsh}
                $num{tag} == $tag{tag}
                $num{version} == $tag{version}
            }
        "#;

        let program = parse_program(src).unwrap();
        let mut sources = MemorySources::default();
        sources.rows.insert(
            "num".into(),
            vec![row(&[
                ("adsh", "0001"),
                ("tag", "Assets"),
                ("version", "v1"),
                ("value", "42"),
                ("uom", "USD"),
                ("ddate", "20250331"),
                ("qtrs", "1"),
                ("segments", ""),
                ("coreg", ""),
            ])],
        );
        sources.rows.insert(
            "sub".into(),
            vec![row(&[("adsh", "0001"), ("cik", "123"), ("name", "MDB")])],
        );
        sources.rows.insert(
            "tag".into(),
            vec![row(&[
                ("tag", "Assets"),
                ("version", "v1"),
                ("tlabel", "Assets"),
            ])],
        );

        let mut sink = MemorySink::default();
        let stats = FactExecutor::execute_program(&program, &mut sources, &mut sink).unwrap();
        assert_eq!(stats.facts_emitted, 1);
        assert_eq!(sink.facts[0].fact_family, "measurement");
        assert_eq!(sink.facts[0].fact_name, "sec_reported");
        assert_eq!(sink.facts[0].predicate, "reported");
        assert_eq!(
            sink.facts[0].values.get("value_number").map(String::as_str),
            Some("42")
        );
        assert_eq!(
            sink.facts[0].subject.as_ref().unwrap().entity_id,
            "sec_company:123"
        );
        assert_eq!(
            sink.facts[0].props.get("qtrs").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            sink.facts[0].props.get("segments").map(String::as_str),
            Some("")
        );
        assert_eq!(
            sink.facts[0].props.get("coreg").map(String::as_str),
            Some("")
        );
        assert!(!sink.facts[0].props.contains_key("props0"));
    }
}
