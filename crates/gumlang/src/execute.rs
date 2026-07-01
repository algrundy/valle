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
/// gumpla-pad implements this by writing canonical CSV rows.
pub trait FactSink {
    fn emit_fact(&mut self, fact: FactInstance) -> Result<()>;
    fn emit_entity(&mut self, entity: EntityInstance) -> Result<()> {
        let _ = entity;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntityInstance {
    pub role: String,
    pub entity_type: String,
    pub entity_id: String,
    pub canonical_name: Option<String>,
    pub confidence: f32,
    pub properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FactInstance {
    pub fact_type: String,
    pub subject: Option<EntityInstance>,
    pub predicate: String,
    pub object: Option<EntityInstance>,
    pub values: BTreeMap<String, String>,
    pub props: BTreeMap<String, String>,
    pub provenance: Vec<String>,
    pub flags: Vec<String>,
    pub confidence: f32,
}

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

                if let Some(entity) = instance.subject.clone() {
                    sink.emit_entity(entity)?;
                    stats.entities_emitted += 1;
                }
                if let Some(entity) = instance.object.clone() {
                    sink.emit_entity(entity)?;
                    stats.entities_emitted += 1;
                }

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
    // If parser captured `fact name @num { ... }`, prefer it.
    if let Some(driver) = fact.driver.as_ref() {
        if source_aliases.contains(driver.as_str()) {
            return Ok(driver.clone());
        }
        return Err(anyhow!(
            "fact `{}` declares unknown driver source `{driver}`",
            fact.name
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
        .ok_or_else(|| anyhow!("could not infer driver source for fact `{}`", fact.name))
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
                for (idx, value) in eval_array_or_single(&assignment.value, bound)?
                    .into_iter()
                    .enumerate()
                {
                    props.insert(format!("{}{}", assignment.key, idx), value);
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

    Ok(FactInstance {
        fact_type: fact.name.clone(),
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
        confidence: 1.0,
    })
}

fn entity_from_assignment(
    role: &str,
    value: &ValueExpr,
    bound: &BoundRows,
) -> Result<EntityInstance> {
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
    } else if let Some(first_ref) = value.refs().into_iter().find(|r| r.sigil == '@') {
        let resolved = eval_ref(&first_ref, bound)?.unwrap_or_default();
        format!("{}:{}", entity_type, resolved)
    } else {
        eval_value(value, bound)?.unwrap_or_else(|| raw.to_string())
    };

    let canonical_name = value
        .refs()
        .into_iter()
        .filter(|r| r.sigil == '@')
        .nth(1)
        .and_then(|r| eval_ref(&r, bound).ok().flatten());

    Ok(EntityInstance {
        role: role.to_string(),
        entity_type,
        entity_id,
        canonical_name,
        confidence: 1.0,
        properties: BTreeMap::new(),
    })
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
        '@' => {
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
    // Best effort for forms like: company @sub(cik)
    // If there is a quoted template, prefer it. Otherwise replace refs in-place.
    if let Some(template) = first_quoted(&value.raw) {
        return Ok(render_template(&template, bound));
    }

    let mut out = value.raw.clone();
    for r in value.refs() {
        if let Some(resolved) = eval_ref(&r, bound)? {
            let needle = if let Some(field) = &r.field {
                format!("@{}({})", r.source, field)
            } else {
                format!("@{}", r.source)
            };
            out = out.replace(&needle, &resolved);
        }
    }
    Ok(out)
}

fn render_template(template: &str, bound: &BoundRows) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = &after[..close];
        let resolved = key
            .split_once('.')
            .and_then(|(source, field_name)| {
                bound.get(source).and_then(|row| field(row, field_name))
            })
            .unwrap_or("");
        out.push_str(resolved);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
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
                .map(|j| {
                    format!(
                        "join @{}({}) == @{}({})",
                        j.left.source, j.left.field, j.right.source, j.right.field
                    )
                })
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
        facts: Vec<FactInstance>,
        entities: Vec<EntityInstance>,
    }

    impl FactSink for MemorySink {
        fn emit_fact(&mut self, fact: FactInstance) -> Result<()> {
            self.facts.push(fact);
            Ok(())
        }

        fn emit_entity(&mut self, entity: EntityInstance) -> Result<()> {
            self.entities.push(entity);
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
            fact sec_reported_measurement @num {
                subject: company "sec_company:{sub.cik}" @sub(name)
                predicate: reported
                object: financial_concept "sec_concept:{num.tag}:{num.version}" @tag(tlabel)
                value_number: @num(value)
                value_unit: @num(uom)
                value_date: @num(ddate)
                props: [@num(qtrs), @num(segments), @num(coreg)]
                provenance: [@num, @sub, @tag]
                @num(adsh) == @sub(adsh)
                @num(tag) == @tag(tag)
                @num(version) == @tag(version)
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
        assert_eq!(sink.facts[0].fact_type, "sec_reported_measurement");
        assert_eq!(sink.facts[0].predicate, "reported");
        assert_eq!(
            sink.facts[0].values.get("value_number").map(String::as_str),
            Some("42")
        );
        assert_eq!(
            sink.facts[0].subject.as_ref().unwrap().entity_id,
            "sec_company:123"
        );
    }
}
