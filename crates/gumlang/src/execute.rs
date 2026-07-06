use crate::ast::declaration::FactDecl;
use crate::ast::prog::Program;
use crate::ast::refuse::{Join, RefUse};
use crate::ast::value::ValueExpr;
use crate::plan::PlanInstruction;
use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashMap, HashSet};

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

        eprintln!("START fact={}", fact.family_name);

        let driver = infer_driver_source(fact, &source_aliases)?;

        eprintln!("DRIVER fact={} driver={}", fact.family_name, driver);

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

            if stats.driver_rows % 1_000 == 0 {
                eprintln!(
                    "PROGRESS fact={} driver_rows={} bound_rows={} emitted={}",
                    fact.family_name, stats.driver_rows, stats.bound_rows, stats.facts_emitted
                );
            }
        }

        eprintln!(
            "DONE fact={} driver_rows={} bound_rows={} facts_emitted={}",
            fact.family_name, stats.driver_rows, stats.bound_rows, stats.facts_emitted
        );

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

/// Pre-built index for a single non-driver source.
///
/// key = field_value → matching rows
pub type FieldIndex = HashMap<String, Vec<SourceRow>>;

/// One source's worth of indexes, keyed by field name.
///
/// source_alias → field_name → field_value → matching rows is too hard to read
/// inline, so this keeps the nested shape named and explicit.
pub type SourceIndex = HashMap<String, FieldIndex>;

/// SourceProvider implementation for one fact execution where the caller has
/// already loaded the involved sources into memory.
///
/// The important bit: only the selected driver source is scanned. Every other
/// source is pre-indexed only on the fields used by that fact's joins.
#[derive(Debug, Clone)]
pub struct IndexedSources {
    /// Raw rows for the driver source.
    driver: String,
    driver_rows: Vec<SourceRow>,

    /// field-level indexes for all non-driver sources:
    /// alias → field → field_value → rows
    indexes: HashMap<String, SourceIndex>,
}

impl IndexedSources {
    pub fn build(
        driver: &str,
        sources: HashMap<String, Vec<SourceRow>>,
        join_fields: &[(String, String)],
    ) -> Self {
        let driver_rows = sources.get(driver).cloned().unwrap_or_default();
        let mut indexes: HashMap<String, SourceIndex> = HashMap::new();

        for (alias, field_name) in join_fields {
            if alias == driver {
                continue;
            }

            let rows = sources.get(alias).cloned().unwrap_or_default();
            let field_index = indexes
                .entry(alias.clone())
                .or_default()
                .entry(field_name.clone())
                .or_default();

            for row in rows {
                let key = row.get(field_name).cloned().unwrap_or_default();
                field_index.entry(key).or_default().push(row);
            }
        }

        Self {
            driver: driver.to_string(),
            driver_rows,
            indexes,
        }
    }

    pub fn driver(&self) -> &str {
        &self.driver
    }

    pub fn indexed_aliases(&self) -> impl Iterator<Item = &String> {
        self.indexes.keys()
    }
}

impl SourceProvider for IndexedSources {
    fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        if alias == self.driver {
            Ok(self.driver_rows.clone())
        } else {
            // Scanning a non-driver source is only a fallback path. The executor
            // should normally reach non-drivers through lookup_source().
            Ok(self
                .indexes
                .get(alias)
                .map(|src| {
                    src.values()
                        .flat_map(|field_index| field_index.values())
                        .flatten()
                        .cloned()
                        .collect()
                })
                .unwrap_or_default())
        }
    }

    fn lookup_source(&mut self, alias: &str, field: &str, value: &str) -> Result<Vec<SourceRow>> {
        Ok(self
            .indexes
            .get(alias)
            .and_then(|src| src.get(field))
            .and_then(|idx| idx.get(value))
            .cloned()
            .unwrap_or_default())
    }
}

/// Return the exact `(alias, field)` pairs that should be indexed for a fact
/// when `driver` is the streaming source.
///
/// Gumpla-pad can use this before execution:
///
/// 1. infer/select driver
/// 2. collect index fields
/// 3. load sources
/// 4. build IndexedSources
/// 5. execute the fact
pub fn join_index_fields(fact: &FactDecl, driver: &str) -> Vec<(String, String)> {
    let mut seen = HashSet::<(String, String)>::new();
    let mut out = Vec::new();

    for join in fact.joins() {
        for side in [&join.left, &join.right] {
            if side.source == driver {
                continue;
            }

            let item = (side.source.clone(), side.field.clone());
            if seen.insert(item.clone()) {
                out.push(item);
            }
        }
    }

    out
}

/// Convenience wrapper for callers that already have all source rows loaded.
/// This is useful for fixtures/benchmarks and gives gumpla-pad the exact shape
/// it needs once it has resolved source objects from SQLite/MinIO/local files.
pub fn execute_fact_with_indexed_sources<S>(
    program: &Program,
    fact: &FactDecl,
    sources: HashMap<String, Vec<SourceRow>>,
    sink: &mut S,
) -> Result<RunStats>
where
    S: FactSink,
{
    let source_aliases = program
        .sources
        .iter()
        .map(|s| s.alias.as_str())
        .collect::<HashSet<_>>();
    let driver = infer_driver_source(fact, &source_aliases)?;
    let join_fields = join_index_fields(fact, &driver);
    let mut indexed = IndexedSources::build(&driver, sources, &join_fields);
    println!(
        "fact {} driver={} join_fields={:?}",
        fact.family_name, driver, join_fields
    );
    FactExecutor::execute_fact(program, fact, &mut indexed, sink)
}

fn infer_driver_source(fact: &FactDecl, source_aliases: &HashSet<&str>) -> Result<String> {
    // 1. Explicit driver always wins.
    //
    // Supported either by the parser-level `fact.driver` field or by a normal
    // assignment inside the fact body:
    //
    //   driver: $num
    //
    // Keeping this as an assignment lets the language stay terse while still
    // giving us an escape hatch when inference is ambiguous.
    if let Some(driver) = fact.driver.as_ref() {
        return validate_driver(fact, driver, source_aliases);
    }

    for assignment in fact.assignments() {
        if assignment.key == "driver" {
            let driver = driver_from_value(&assignment.value)?;
            return validate_driver(fact, &driver, source_aliases);
        }
    }

    // 2. Gather source usage. The key idea:
    //
    //   driver = the source whose rows create candidate facts
    //
    // For measurement facts, value_* fields are usually the best signal.
    // For identity/relation facts, subject/object refs are the next-best signal.
    // Joins matter too, but they should not dominate value-producing fields.
    let mut all_refs = BTreeMap::<String, usize>::new();
    let mut value_refs = BTreeMap::<String, usize>::new();
    let mut structural_refs = BTreeMap::<String, usize>::new();
    let mut join_refs = BTreeMap::<String, usize>::new();
    let mut weighted = BTreeMap::<String, usize>::new();

    for assignment in fact.assignments() {
        if assignment.key == "driver" {
            continue;
        }

        let refs = assignment.value.refs();
        for r in refs {
            if !source_aliases.contains(r.source.as_str()) {
                continue;
            }

            *all_refs.entry(r.source.clone()).or_default() += 1;

            let weight = match assignment.key.as_str() {
                // These are the strongest evidence that a source row produces
                // one candidate fact. SEC measurements should therefore drive
                // from `num`, because value_number/value_unit/value_date are all
                // sourced from num.
                key if key.starts_with("value_") => {
                    *value_refs.entry(r.source.clone()).or_default() += 1;
                    100
                }
                // Subject/object construction is also semantic, but weaker than
                // value fields because joins often contribute display/type info.
                "subject" | "object" => {
                    *structural_refs.entry(r.source.clone()).or_default() += 1;
                    20
                }
                // Props/context describe the fact, but should rarely choose the
                // driver by themselves unless there is no stronger signal.
                "props" | "context" => 3,
                // Provenance only says which sources contributed. It should not
                // influence driver selection.
                "provenance" => 0,
                // Predicate/confidence/literals usually do not contain refs, but
                // if they do, keep them weak.
                _ => 1,
            };

            *weighted.entry(r.source).or_default() += weight;
        }
    }

    for j in fact.joins() {
        if source_aliases.contains(j.left.source.as_str()) {
            *join_refs.entry(j.left.source.clone()).or_default() += 1;
            *weighted.entry(j.left.source.clone()).or_default() += 5;
            *all_refs.entry(j.left.source.clone()).or_default() += 1;
        }
        if source_aliases.contains(j.right.source.as_str()) {
            *join_refs.entry(j.right.source.clone()).or_default() += 1;
            *weighted.entry(j.right.source.clone()).or_default() += 5;
            *all_refs.entry(j.right.source.clone()).or_default() += 1;
        }
    }

    // 3. Trivial case: only one source is referenced by the fact.
    if all_refs.len() == 1 {
        return Ok(all_refs.into_keys().next().unwrap());
    }

    // 4. If exactly one source contributes value_* fields, use it.
    // This catches the most important case: measurement facts driven by NUM.
    if value_refs.len() == 1 {
        return Ok(value_refs.into_keys().next().unwrap());
    }

    // 5. If multiple sources contribute values, choose the one with the most
    // value-field refs. Ties fall through to the weighted score below.
    if let Some((alias, score)) = unique_max(&value_refs) {
        if score > 0 {
            return Ok(alias);
        }
    }

    // 6. If there are no value fields, prefer a unique structural source.
    // This handles identity/company facts and many relation facts.
    if value_refs.is_empty() {
        if structural_refs.len() == 1 {
            return Ok(structural_refs.into_keys().next().unwrap());
        }
        if let Some((alias, score)) = unique_max(&structural_refs) {
            if score > 0 {
                return Ok(alias);
            }
        }
    }

    // 7. Final fallback: weighted score. This is still deterministic, but if it
    // ties, force the user to add `driver: $alias` rather than guessing wrong.
    if let Some((alias, score)) = unique_max(&weighted) {
        if score > 0 {
            return Ok(alias);
        }
    }

    Err(anyhow!(
        "could not infer driver source for fact `{}`; add `driver: $alias`",
        fact.family_name
    ))
}

fn validate_driver(
    fact: &FactDecl,
    driver: &str,
    source_aliases: &HashSet<&str>,
) -> Result<String> {
    if source_aliases.contains(driver) {
        Ok(driver.to_string())
    } else {
        Err(anyhow!(
            "fact `{}` declares unknown driver source `{driver}`",
            fact.family_name
        ))
    }
}

fn driver_from_value(value: &ValueExpr) -> Result<String> {
    if let Some(source) = value.source.as_ref() {
        return Ok(source.clone());
    }

    if let Some(r) = value
        .refs()
        .into_iter()
        .find(|r| r.sigil == '$' || r.sigil == '@')
    {
        return Ok(r.source);
    }

    let raw = value.raw.trim();
    if let Some(alias) = raw.strip_prefix('$').or_else(|| raw.strip_prefix('@')) {
        let alias = alias
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .next()
            .unwrap_or(alias)
            .trim();
        if !alias.is_empty() {
            return Ok(alias.to_string());
        }
    }

    Err(anyhow!(
        "bad driver expression `{}`; expected `$alias`",
        value.raw
    ))
}

fn unique_max(counts: &BTreeMap<String, usize>) -> Option<(String, usize)> {
    let mut best: Option<(&String, usize)> = None;
    let mut tied = false;

    for (alias, score) in counts {
        match best {
            None => {
                best = Some((alias, *score));
                tied = false;
            }
            Some((_, best_score)) if *score > best_score => {
                best = Some((alias, *score));
                tied = false;
            }
            Some((_, best_score)) if *score == best_score => {
                tied = true;
            }
            _ => {}
        }
    }

    if tied {
        None
    } else {
        best.map(|(alias, score)| (alias.clone(), score))
    }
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
    fn indexed_sources_lookup_join_fields() {
        let mut rows = HashMap::new();
        rows.insert(
            "num".into(),
            vec![row(&[
                ("adsh", "0001"),
                ("tag", "Assets"),
                ("version", "v1"),
            ])],
        );
        rows.insert(
            "sub".into(),
            vec![
                row(&[("adsh", "0001"), ("cik", "123")]),
                row(&[("adsh", "0002"), ("cik", "456")]),
            ],
        );
        rows.insert(
            "tag".into(),
            vec![row(&[
                ("tag", "Assets"),
                ("version", "v1"),
                ("tlabel", "Assets"),
            ])],
        );

        let join_fields = vec![
            ("sub".to_string(), "adsh".to_string()),
            ("tag".to_string(), "tag".to_string()),
            ("tag".to_string(), "version".to_string()),
        ];

        let mut indexed = IndexedSources::build("num", rows, &join_fields);

        assert_eq!(indexed.scan_source("num").unwrap().len(), 1);
        assert_eq!(
            indexed.lookup_source("sub", "adsh", "0001").unwrap().len(),
            1
        );
        assert_eq!(
            indexed
                .lookup_source("sub", "adsh", "missing")
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            indexed.lookup_source("tag", "tag", "Assets").unwrap().len(),
            1
        );
        assert_eq!(
            indexed.lookup_source("tag", "version", "v1").unwrap().len(),
            1
        );
    }

    #[test]
    fn join_index_fields_ignores_driver_side() {
        let src = r#"
            #{num}[num.tsv]
            #{sub}[sub.tsv]
            #{tag}[tag.tsv]
            fact measurement.sec_reported {
                subject: filing "sec_filing:{$sub{adsh}}" $sub{form}
                predicate: reported
                object: financial_concept "sec_concept:{$num{tag}}:{$num{version}}" $tag{tlabel}
                value_number: $num{value}
                provenance: [$num, $sub, $tag]
                $num{adsh} == $sub{adsh}
                $num{tag} == $tag{tag}
                $num{version} == $tag{version}
            }
        "#;

        let program = parse_program(src).unwrap();
        let fields = join_index_fields(&program.facts[0], "num");

        assert!(fields.contains(&("sub".to_string(), "adsh".to_string())));
        assert!(fields.contains(&("tag".to_string(), "tag".to_string())));
        assert!(fields.contains(&("tag".to_string(), "version".to_string())));
        assert!(!fields.contains(&("num".to_string(), "adsh".to_string())));
    }

    #[test]
    fn infers_measurement_driver_from_value_fields() {
        let src = r#"
            #{num}[num.tsv]
            #{sub}[sub.tsv]
            #{tag}[tag.tsv]
            fact measurement.sec_reported {
                subject: filing "sec_filing:{$sub{adsh}}" $sub{form}
                predicate: reported
                object: financial_concept "sec_concept:{$num{tag}}:{$num{version}}" $tag{tlabel}
                value_number: $num{value}
                value_unit: $num{uom}
                value_date: $num{ddate}
                props: [$num{qtrs}, $num{segments}, $num{coreg}, $tag{doc}]
                provenance: [$num, $sub, $tag]
                $num{adsh} == $sub{adsh}
                $num{tag} == $tag{tag}
                $num{version} == $tag{version}
            }
        "#;

        let program = parse_program(src).unwrap();
        let aliases = program
            .sources
            .iter()
            .map(|s| s.alias.as_str())
            .collect::<HashSet<_>>();
        let driver = infer_driver_source(&program.facts[0], &aliases).unwrap();
        assert_eq!(driver, "num");
    }

    #[test]
    fn explicit_driver_assignment_wins() {
        let src = r#"
            #{num}[num.tsv]
            #{sub}[sub.tsv]
            fact relation.example {
                driver: $sub
                subject: company "sec_company:{$sub{cik}}" $sub{name}
                predicate: related_to
                object: filing "sec_filing:{$num{adsh}}" $num{tag}
                $num{adsh} == $sub{adsh}
            }
        "#;

        let program = parse_program(src).unwrap();
        let aliases = program
            .sources
            .iter()
            .map(|s| s.alias.as_str())
            .collect::<HashSet<_>>();
        let driver = infer_driver_source(&program.facts[0], &aliases).unwrap();
        assert_eq!(driver, "sub");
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
