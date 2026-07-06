use crate::ast::{
    declaration::{FactDecl, SourceDecl},
    prog::Program,
    refuse::{Flag, Gazetteer, Join},
    value::ValueExpr,
};
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};

/// Runtime context passed through compiled steps.
/// Keep this thin. Add SQLite/ClickHouse handles in gumpla-engine, not gumlang.
#[derive(Debug, Default)]
pub struct RuntimeCtx {
    pub vars: HashMap<String, String>,
    pub events: Vec<String>,
}

pub type Step = Box<dyn FnOnce(&mut RuntimeCtx) -> Result<()> + Send + 'static>;

pub struct ActionPlan {
    pub plan_id: String,
    pub requires: Vec<String>,
    pub steps: Vec<Step>,
    /// Inspectable, serializable-ish bytecode surface.
    /// This is what SQLite can store as rows/json later instead of opaque closures.
    pub instructions: Vec<PlanInstruction>,
}

impl ActionPlan {
    pub fn run(mut self, ctx: &mut RuntimeCtx) -> Result<()> {
        for step in self.steps.drain(..) {
            step(ctx)?;
        }
        Ok(())
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct PlanInstruction {
    pub op: String,
    pub fact: Option<String>,
    pub key: Option<String>,
    pub value: Option<ValueExpr>,
    pub source: Option<SourceDecl>,
    pub join: Option<Join>,
    pub flag: Option<Flag>,
    pub gazetteer: Option<Gazetteer>,
}

impl PlanInstruction {
    fn op(op: impl Into<String>) -> Self {
        Self {
            op: op.into(),
            fact: None,
            key: None,
            value: None,
            source: None,
            join: None,
            flag: None,
            gazetteer: None,
        }
    }
}

pub fn compile_plan(program: Program) -> Result<Vec<ActionPlan>> {
    let mut aliases = HashSet::new();
    for src in &program.sources {
        aliases.insert(src.alias.clone());
    }

    let mut plans = Vec::new();
    for fact in program.facts {
        validate_fact_refs(&fact, &aliases)?;
        plans.push(compile_fact(&program.sources, fact));
    }

    Ok(plans)
}

fn compile_fact(sources: &[SourceDecl], fact: FactDecl) -> ActionPlan {
    let plan_id = format!("fact:{}", fact.family_name);
    let requires = sources.iter().map(|s| s.alias.clone()).collect::<Vec<_>>();

    let mut steps: Vec<Step> = Vec::new();
    let mut instructions: Vec<PlanInstruction> = Vec::new();

    for s in sources.iter().cloned() {
        let mut instr = PlanInstruction::op("resolve_source");
        instr.source = Some(s.clone());
        instructions.push(instr);

        steps.push(Box::new(move |ctx| {
            // In engine: resolve locator templates against ctx.vars and SQLite inventory.
            ctx.events.push(format!(
                "resolve_source kind={} alias={} locator={}",
                s.kind, s.alias, s.locator
            ));
            Ok(())
        }));
    }

    let fact_name = fact.family_name.clone();
    let mut begin = PlanInstruction::op("begin_fact");
    begin.fact = Some(fact_name.clone());
    instructions.push(begin);

    if let Some(driver) = fact.driver.clone() {
        let mut instr = PlanInstruction::op("driver");
        instr.fact = Some(fact_name.clone());
        instr.key = Some(driver.clone());
        instructions.push(instr);

        steps.push(Box::new(move |ctx| {
            ctx.events.push(format!("driver @{}", driver));
            Ok(())
        }));
    }

    let joins = fact.joins().cloned().collect::<Vec<_>>();
    for j in &joins {
        let mut instr = PlanInstruction::op("join");
        instr.fact = Some(fact_name.clone());
        instr.join = Some(j.clone());
        instructions.push(instr);
    }

    steps.push(Box::new(move |ctx| {
        ctx.events.push(format!("begin_fact {}", fact_name));
        for j in joins {
            ctx.events
                .push(format!("join {} == {}", j.left.raw, j.right.raw));
        }
        Ok(())
    }));

    for a in fact.assignments().cloned() {
        let mut instr = PlanInstruction::op("assign");
        instr.fact = Some(fact.family_name.clone());
        instr.key = Some(a.key.clone());
        instr.value = Some(a.value.clone());
        instructions.push(instr);

        steps.push(Box::new(move |ctx| {
            // In engine: map assignment key/value into canonical fact columns or enrichment calls.
            ctx.events
                .push(format!("assign {} := {}", a.key, display_value(&a.value)));
            Ok(())
        }));
    }

    for f in fact.flags().cloned() {
        let mut instr = PlanInstruction::op("flag");
        instr.fact = Some(fact.family_name.clone());
        instr.flag = Some(f.clone());
        instructions.push(instr);

        steps.push(Box::new(move |ctx| {
            // In engine: compile as ingest predicate / ClickHouse expression / warning producer.
            ctx.events
                .push(format!("flag {} {}", f.field, f.predicate.raw));
            Ok(())
        }));
    }

    for g in fact.gazetteers().cloned() {
        let mut instr = PlanInstruction::op("gazetteer");
        instr.fact = Some(fact.family_name.clone());
        instr.gazetteer = Some(g.clone());
        instructions.push(instr);

        steps.push(Box::new(move |ctx| {
            // In engine: register gazetteer with extractor/enrichment step.
            ctx.events
                .push(format!("gazetteer {} weight={}", g.path, g.confidence));
            Ok(())
        }));
    }

    let end_name = fact.family_name.clone();
    let mut emit = PlanInstruction::op("emit_fact");
    emit.fact = Some(end_name.clone());
    instructions.push(emit);

    steps.push(Box::new(move |ctx| {
        // In engine: emit staged CSV or ClickHouse insert/select.
        ctx.events.push(format!("emit_fact {}", end_name));
        Ok(())
    }));

    ActionPlan {
        plan_id,
        requires,
        steps,
        instructions,
    }
}

fn display_value(value: &ValueExpr) -> String {
    if !value.raw.is_empty() {
        return value.raw.clone();
    }
    match value.kind.as_str() {
        "array" => format!(
            "[{}]",
            value
                .items
                .iter()
                .map(display_value)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => format!("{:?}", value),
    }
}

fn validate_fact_refs(fact: &FactDecl, aliases: &HashSet<String>) -> Result<()> {
    if let Some(driver) = &fact.driver {
        validate_alias(driver, aliases, &format!("@{}", driver))?;
    }
    for a in fact.assignments() {
        for r in a.value.refs() {
            validate_alias(&r.source, aliases, &a.value.raw)?;
        }
    }
    for j in fact.joins() {
        validate_alias(&j.left.source, aliases, &j.left.raw)?;
        validate_alias(&j.right.source, aliases, &j.right.raw)?;
    }
    for g in fact.gazetteers() {
        if g.path.trim().is_empty() {
            return Err(anyhow!(
                "fact `{}` has empty gazetteer path",
                fact.family_name
            ));
        }
        if !(0.0..=1.0).contains(&g.confidence) {
            return Err(anyhow!(
                "fact `{}` gazetteer `{}` has invalid confidence {}",
                fact.family_name,
                g.path,
                g.confidence
            ));
        }
    }
    Ok(())
}

fn validate_alias(alias: &str, aliases: &HashSet<String>, raw: &str) -> Result<()> {
    if !aliases.contains(alias) {
        return Err(anyhow!("unknown source alias `{alias}` in `{raw}`"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_program;

    #[test]
    fn compiles_and_runs_closure_plan() {
        let src = r#"
            #{f1}[sec_2025q{.}_num]
            #{f2}[sec_2025q{.}_sub]
            fact measurement.sec_reported {
                subject: company $f2{cik}
                value_number: $f1{value}
                provenance: [$f1, $f2]
                $f1{adsh} == $f2{adsh}
                flag -> value_number ^[0-9]{12,}
            }
        "#;
        let program = parse_program(src).unwrap();
        let mut plans = compile_plan(program).unwrap();
        let plan = plans.pop().unwrap();
        assert!(plan.instructions.iter().any(|i| i.op == "assign"));
        let mut ctx = RuntimeCtx::default();
        plan.run(&mut ctx).unwrap();
        assert!(ctx
            .events
            .iter()
            .any(|e| e == "emit_fact measurement.sec_reported"));
    }
}
