//! Translation between the public protobuf query contract and Valang.
//!
//! This module is the only API-layer knowledge Valang needs. The protobuf is
//! stable and frontend-friendly; parser and AST types remain private to Valang.

use std::{error::Error, fmt};

use valang::{
    BlueprintRef, FrontendQueryContract, QueryManifest, QueryOperator as ValangOperator,
    QueryOrder as ValangOrder, QueryPredicate as ValangPredicate, SortDirection as ValangDirection,
};

use crate::proto::{PredicateOperator, QueryContract, SortDirection, scalar_value};

pub const QUERY_CONTRACT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryContractError {
    pub field: &'static str,
    pub message: String,
}

impl QueryContractError {
    fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

impl fmt::Display for QueryContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.field, self.message)
    }
}

impl Error for QueryContractError {}

pub fn lower(contract: &QueryContract) -> Result<FrontendQueryContract, QueryContractError> {
    if contract.contract_version != QUERY_CONTRACT_VERSION {
        return Err(QueryContractError::new(
            "contract_version",
            format!("expected version {QUERY_CONTRACT_VERSION}"),
        ));
    }
    if contract.query_id.trim().is_empty() {
        return Err(QueryContractError::new("query_id", "query id is required"));
    }
    if contract.world_id.trim().is_empty() {
        return Err(QueryContractError::new("world_id", "world id is required"));
    }
    let components = contract
        .components
        .as_ref()
        .ok_or_else(|| QueryContractError::new("components", "component match is required"))?;
    // Schema v4 dropped `any`/`none`/`changed` from the query plane — a
    // query now just names the facts/blueprints it targets (`all`), and
    // VGate/the fact compiler own composition semantics, not this contract.
    // The wire message keeps all four fields for backward compatibility, but
    // silently ignoring a caller-supplied `none`/`any`/`changed` here would
    // be a correctness bug (a query could return rows the caller meant to
    // exclude), so an unsupported field is a hard rejection, not a no-op.
    if !components.any.is_empty() || !components.none.is_empty() || !components.changed.is_empty()
    {
        return Err(QueryContractError::new(
            "components",
            "queries only support `all` targets; `any`/`none`/`changed` no longer apply",
        ));
    }
    if components.all.is_empty() {
        return Err(QueryContractError::new(
            "components.all",
            "at least one target is required",
        ));
    }
    if contract.projections.is_empty() {
        return Err(QueryContractError::new(
            "projections",
            "at least one projection is required",
        ));
    }

    let predicates = contract
        .predicates
        .iter()
        .map(|predicate| {
            if predicate.component_id.trim().is_empty() || predicate.field.trim().is_empty() {
                return Err(QueryContractError::new(
                    "predicates",
                    "component_id and field are required",
                ));
            }
            let operator = match PredicateOperator::try_from(predicate.operator).ok() {
                Some(PredicateOperator::Eq) => ValangOperator::Eq,
                Some(PredicateOperator::NotEq) => ValangOperator::NotEq,
                Some(PredicateOperator::GreaterThan) => ValangOperator::GreaterThan,
                Some(PredicateOperator::GreaterOrEqual) => ValangOperator::GreaterOrEqual,
                Some(PredicateOperator::LessThan) => ValangOperator::LessThan,
                Some(PredicateOperator::LessOrEqual) => ValangOperator::LessOrEqual,
                Some(PredicateOperator::Contains) => ValangOperator::Contains,
                Some(PredicateOperator::Prefix) => ValangOperator::Prefix,
                _ => {
                    return Err(QueryContractError::new(
                        "predicates.operator",
                        "operator is required",
                    ));
                }
            };
            let value = predicate
                .value
                .as_ref()
                .and_then(|value| value.kind.as_ref())
                .map(encode_scalar)
                .ok_or_else(|| {
                    QueryContractError::new("predicates.value", "scalar value is required")
                })?;
            Ok(ValangPredicate {
                component: predicate.component_id.clone(),
                field: predicate.field.clone(),
                operator,
                value,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let select = contract
        .projections
        .iter()
        .map(|projection| {
            if projection.field.trim().is_empty() {
                return Err(QueryContractError::new(
                    "projections.field",
                    "field is required",
                ));
            }
            Ok(if projection.component_id.is_empty() {
                format!("tram.{}", projection.field)
            } else {
                format!("{}.{}", projection.component_id, projection.field)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let order_by = contract
        .order_by
        .iter()
        .map(|order| {
            if order.field.trim().is_empty() {
                return Err(QueryContractError::new(
                    "order_by.field",
                    "field is required",
                ));
            }
            let direction = match SortDirection::try_from(order.direction).ok() {
                Some(SortDirection::Ascending) => ValangDirection::Ascending,
                Some(SortDirection::Descending) => ValangDirection::Descending,
                _ => {
                    return Err(QueryContractError::new(
                        "order_by.direction",
                        "direction is required",
                    ));
                }
            };
            Ok(ValangOrder {
                field: order.field.clone(),
                direction,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let targets = components
        .all
        .iter()
        .map(|value| parse_blueprint_ref(value))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(FrontendQueryContract {
        id: contract.query_id.clone(),
        world: contract.world_id.clone(),
        targets,
        predicates,
        select,
        order_by,
        limit: contract.limit,
    })
}

/// Parses one `components.all` entry as a blueprint reference — `name` or
/// `name@version` — matching Valang's own `versioned_ident` grammar, so a
/// caller can pin a fact's version (`annual-revenue@1.0.0`) the same way a
/// `.val` file would.
fn parse_blueprint_ref(value: &str) -> Result<BlueprintRef, QueryContractError> {
    if value.trim().is_empty() {
        return Err(QueryContractError::new(
            "components.all",
            "target name is empty",
        ));
    }
    Ok(match value.split_once('@') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => {
            BlueprintRef::versioned(name, version)
        }
        _ => BlueprintRef::unversioned(value),
    })
}

pub fn compile_contract(contract: &QueryContract) -> Result<QueryManifest, QueryContractError> {
    lower(contract)?
        .compile()
        .map_err(|error| QueryContractError::new("query", error.to_string()))
}

/// Values are typed before encoding. Strings are hex encoded so arbitrary
/// frontend text cannot break Valang list or predicate delimiters.
fn encode_scalar(value: &scalar_value::Kind) -> String {
    match value {
        scalar_value::Kind::StringValue(value) => {
            let encoded = value
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            format!("string:{encoded}")
        }
        scalar_value::Kind::IntegerValue(value) => format!("integer:{value}"),
        scalar_value::Kind::NumberValue(value) => format!("number:{value}"),
        scalar_value::Kind::BooleanValue(value) => format!("boolean:{value}"),
    }
}
