use anyhow::Result;
use virlang::{
    compile_plan, execute_instructions, parse_program, InstructionExecutor, PlanInstruction,
};

use crate::registry::SourceRegistry;

/// gumpla-pad implementation of the gumlang instruction runtime.
///
/// This is intentionally a skeleton. It resolves source ids through the
/// registry and records what the concrete executor should do next. File IO,
/// MinIO reads, and ClickHouse handoff should live here, not in gumlang.
pub struct PadInstructionExecutor<'a, R: SourceRegistry> {
    pub registry: &'a R,
    pub events: Vec<String>,
}

impl<'a, R: SourceRegistry> PadInstructionExecutor<'a, R> {
    pub fn new(registry: &'a R) -> Self {
        Self {
            registry,
            events: Vec::new(),
        }
    }
}

impl<R: SourceRegistry> InstructionExecutor for PadInstructionExecutor<'_, R> {
    fn execute_instruction(&mut self, instruction: &PlanInstruction) -> Result<()> {
        match instruction.op.as_str() {
            "resolve_source" => {
                if let Some(source) = &instruction.source {
                    // The gum source locator is logical. In the first pass it may
                    // already be a source_id. Later this can do template binding:
                    // sec_2025q{.}_num -> sec_2025q1_num.
                    let logical_id = &source.locator;
                    let meta = self.registry.get_source(logical_id)?;
                    match meta {
                        Some(meta) => self.events.push(format!(
                            "resolved {} -> {}/{} delimiter/input registered",
                            source.alias, meta.artifact.bucket, meta.artifact.object_key
                        )),
                        None => self
                            .events
                            .push(format!("unresolved {} -> {}", source.alias, logical_id)),
                    }
                }
            }
            "begin_fact" => self.events.push(format!(
                "begin_fact {}",
                instruction.fact.as_deref().unwrap_or("")
            )),
            "join" => {
                if let Some(join) = &instruction.join {
                    self.events.push(format!(
                        "join @{}({}) == @{}({})",
                        join.left.source, join.left.field, join.right.source, join.right.field
                    ));
                }
            }
            "assign" => self.events.push(format!(
                "assign {} := {}",
                instruction.key.as_deref().unwrap_or(""),
                instruction
                    .value
                    .as_ref()
                    .map(|v| v.raw.as_str())
                    .unwrap_or("")
            )),
            "flag" => {
                if let Some(flag) = &instruction.flag {
                    self.events
                        .push(format!("flag {} {}", flag.field, flag.predicate.raw));
                }
            }
            "gazetteer" => {
                if let Some(gazetteer) = &instruction.gazetteer {
                    self.events.push(format!(
                        "gazetteer {} weight={}",
                        gazetteer.path, gazetteer.confidence
                    ));
                }
            }
            "emit_fact" => self.events.push(format!(
                "emit_fact {}",
                instruction.fact.as_deref().unwrap_or("")
            )),
            _ => self.events.push(instruction.op.clone()),
        }
        Ok(())
    }
}

/// Parse a .gum string, compile it, and run the inspectable instruction stream
/// through a gumpla-pad executor.
pub fn execute_gum_with_registry<R: SourceRegistry>(
    gum_source: &str,
    registry: &R,
) -> Result<Vec<String>> {
    let program = parse_program(gum_source)?;
    let plans = compile_plan(program)?;
    let mut out = Vec::new();
    for plan in plans {
        let mut executor = PadInstructionExecutor::new(registry);
        execute_instructions(&plan.instructions, &mut executor)?;
        out.extend(executor.events);
    }
    Ok(out)
}
