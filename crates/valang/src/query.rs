//! Stable frontend query contract and deterministic Valang rendering.
//!
//! Schema v4 dropped the `all`/`any`/`none`/`changed` composition-match shape for
//! queries — `lower_query` only ever reads a query's `all` field, and
//! `known_fields("query")` no longer lists `any`/`none`/`changed` — in favor
//! of `targets: Vec<BlueprintRef>`, a plain list of the facts/blueprints the
//! query reads. This contract follows suit rather than carrying dead fields
//! forward.

use crate::{
    BlueprintRef, CompileError, CompileOptions, LanguageProfile, QueryManifest, QueryOrder,
    QueryPredicate, SortDirection, compile,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontendQueryContract {
    pub id: String,
    pub world: String,
    /// Facts/blueprints this query reads, e.g. `annual-revenue@1.0.0`.
    pub targets: Vec<BlueprintRef>,
    pub predicates: Vec<QueryPredicate>,
    pub select: Vec<String>,
    pub order_by: Vec<QueryOrder>,
    pub limit: u32,
}

impl FrontendQueryContract {
    /// Renders the public contract into Valang source. No parser nodes or AST
    /// types cross the frontend/API boundary.
    pub fn to_valang(&self) -> String {
        let targets = self
            .targets
            .iter()
            .map(BlueprintRef::render)
            .collect::<Vec<_>>();
        // `component.field|operator|value` — joined by `.` between
        // component and field, then `|` for the rest. Must stay in sync
        // with `compiler::parse_predicate`, which parses this exact shape.
        let predicates = self
            .predicates
            .iter()
            .map(|predicate| {
                format!(
                    "{}.{}|{}|{}",
                    predicate.component,
                    predicate.field,
                    predicate.operator.token(),
                    predicate.value
                )
            })
            .collect::<Vec<_>>();
        let orders = self
            .order_by
            .iter()
            .map(|order| {
                let direction = match order.direction {
                    SortDirection::Ascending => "asc",
                    SortDirection::Descending => "desc",
                };
                format!("{}|{direction}", order.field)
            })
            .collect::<Vec<_>>();
        format!(
            "query {} {{\n    world: {}\n    all: {}\n    where: {}\n    select: {}\n    order-by: {}\n    limit: {}\n}}\n",
            self.id,
            self.world,
            render_list(&targets),
            render_list(&predicates),
            render_list(&self.select),
            render_list(&orders),
            self.limit,
        )
    }

    pub fn compile(&self) -> Result<QueryManifest, CompileError> {
        let source = self.to_valang();
        let manifest = compile(&source, CompileOptions::client(LanguageProfile::Valle))?;
        Ok(manifest
            .queries
            .into_iter()
            .next()
            .expect("one rendered query"))
    }
}

fn render_list(values: &[String]) -> String {
    format!("[{}]", values.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryOperator;

    #[test]
    fn frontend_contract_morphs_to_valang_without_exposing_an_ast() {
        let contract = FrontendQueryContract {
            id: "moving-trams".into(),
            world: "sec-research".into(),
            targets: vec![BlueprintRef::versioned("annual-revenue", "1.0.0")],
            predicates: vec![QueryPredicate {
                component: "annual-revenue".into(),
                field: "amount-usd".into(),
                operator: QueryOperator::GreaterOrEqual,
                value: "1000000000".into(),
            }],
            select: vec!["annual-revenue.company-cik".into()],
            order_by: vec![QueryOrder {
                field: "annual-revenue.amount-usd".into(),
                direction: SortDirection::Descending,
            }],
            limit: 25,
        };
        let source = contract.to_valang();
        assert!(source.starts_with("query moving-trams"));
        let query = contract.compile().unwrap();
        assert_eq!(query.world, "sec-research");
        assert_eq!(query.targets, contract.targets);
        assert_eq!(query.predicates[0].operator, QueryOperator::GreaterOrEqual);
        assert_eq!(query.predicates[0].component, "annual-revenue");
        assert_eq!(query.predicates[0].field, "amount-usd");
        assert_eq!(query.limit, 25);
    }
}
