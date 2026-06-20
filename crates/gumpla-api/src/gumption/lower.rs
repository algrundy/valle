use crate::gumption::ast::{GumptionQuery, GumptionScript, OperationBlock};
use crate::gumption::aux::lower::queries::{
    lower_compare_query, lower_fact_like_query, lower_flows_query, lower_mentions_query,
    lower_outliers_query, lower_profile_query, lower_timeline_query,
};
use crate::gumption::validate::validate_gumption;

#[derive(Debug, Clone, PartialEq)]
pub struct ClickHouseQuery {
    pub label: String,
    pub sql: String,
    pub params: Vec<ClickHouseParam>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClickHouseParam {
    pub name: String,
    pub clickhouse_type: ClickHouseType,
    pub value: ClickHouseValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickHouseType {
    String,
    Float64,
    UInt8,
}

impl ClickHouseType {
    pub fn as_clickhouse(&self) -> &'static str {
        match self {
            ClickHouseType::String => "String",
            ClickHouseType::Float64 => "Float64",
            ClickHouseType::UInt8 => "UInt8",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClickHouseValue {
    String(String),
    Float64(f64),
    UInt8(u8),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClickHouseScript {
    pub queries: Vec<ClickHouseQuery>,
}

#[derive(Debug, Clone)]
pub struct LowerOptions {
    pub database: String,
    pub default_limit: u64,
    pub max_limit: u64,

    /// Semantic entity-reference columns used when lowering `from entities { topic = ... }`
    /// against operation-specific tables.
    ///
    /// These are column *names*, not arbitrary SQL fragments. They are quoted and prefixed
    /// with the active table alias by the lowerer.
    pub facts_entity_ref_column: String,
    pub mentions_entity_ref_column: String,
    pub entities_entity_ref_column: String,

    /// Topic membership table name inside `database`.
    pub topic_membership_table: String,
}

impl Default for LowerOptions {
    fn default() -> Self {
        Self {
            database: "gumpla".to_string(),
            default_limit: 100,
            max_limit: 1_000,
            facts_entity_ref_column: "subject_id".to_string(),
            mentions_entity_ref_column: "candidate_entity_id".to_string(),
            entities_entity_ref_column: "entity_id".to_string(),
            topic_membership_table: "entity_topic_membership".to_string(),
        }
    }
}

pub fn lower_gumption_to_clickhouse(script: &GumptionScript) -> anyhow::Result<ClickHouseScript> {
    lower_gumption_to_clickhouse_with_options(script, &LowerOptions::default())
}

pub fn lower_gumption_to_clickhouse_with_options(
    script: &GumptionScript,
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseScript> {
    validate_gumption(script)?;

    let mut queries = Vec::with_capacity(script.queries.len());
    for query in &script.queries {
        queries.push(lower_query(query, options)?);
    }

    Ok(ClickHouseScript { queries })
}

fn lower_query(query: &GumptionQuery, options: &LowerOptions) -> anyhow::Result<ClickHouseQuery> {
    match &query.operation {
        OperationBlock::Facts(op) => {
            lower_fact_like_query("facts", &query.selector, &op.items, options)
        }
        OperationBlock::Timeline(op) => lower_timeline_query(&query.selector, &op.items, options),
        OperationBlock::Mentions(op) => lower_mentions_query(&query.selector, &op.items, options),
        OperationBlock::Profile(op) => lower_profile_query(&query.selector, &op.items, options),
        OperationBlock::Search(op) => lower_mentions_query(&query.selector, &op.items, options),
        OperationBlock::Outliers(op) => lower_outliers_query(&query.selector, &op.items, options),
        OperationBlock::Compare(op) => lower_compare_query(&query.selector, op, options),
        OperationBlock::Flows(op) => lower_flows_query(&query.selector, &op.items, options),
    }
}
