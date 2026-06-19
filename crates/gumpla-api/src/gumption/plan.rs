use crate::gumption::ast::GumptionScript;
use crate::gumption::validate::validate_gumption;

#[derive(Debug, Clone)]
pub struct GumptionPlan {
    pub script: GumptionScript,
}

pub fn plan_gumption(script: &GumptionScript) -> anyhow::Result<GumptionPlan> {
    validate_gumption(script)?;
    Ok(GumptionPlan {
        script: script.clone(),
    })
}
