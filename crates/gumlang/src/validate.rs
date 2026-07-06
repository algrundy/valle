use crate::ast::{
    declaration::{Assignment, FactDecl, Row, SourceDecl},
    prog::Program,
    refuse::{FieldRef, Flag, Gazetteer, Join, Predicate},
    value::ValueExpr,
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

pub fn validate_program_sources(program: &Program) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for source in &program.sources {
        if source.locator.trim().is_empty() {
            return Err(anyhow!("source `{}` has empty locator", source.alias));
        }
        if !seen.insert(source.alias.as_str()) {
            return Err(anyhow!("duplicate source alias `{}`", source.alias));
        }
    }
    Ok(())
}

pub fn validate_fact_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(anyhow!("fact missing name"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        return Err(anyhow!("invalid fact name `{name}`"));
    }
    Ok(())
}
