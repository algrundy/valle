//! Stable frontend query contract and deterministic Valang rendering.

use crate::{
    CompileError, CompileOptions, ComponentQueryManifest, LanguageProfile, QueryManifest,
    QueryOrder, QueryPredicate, SortDirection, compile,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontendQueryContract {
    pub id: String,
    pub world: String,
    pub components: ComponentQueryManifest,
    pub predicates: Vec<QueryPredicate>,
    pub select: Vec<String>,
    pub order_by: Vec<QueryOrder>,
    pub limit: u32,
}

impl FrontendQueryContract {
    /// Renders the public contract into Valang source. No parser nodes or AST
    /// types cross the frontend/API boundary.
    pub fn to_valang(&self) -> String {
        let predicates = self
            .predicates
            .iter()
            .map(|predicate| {
                format!(
                    "{}|{}|{}|{}",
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
            "query {} {{\n    world: {}\n    all: {}\n    any: {}\n    none: {}\n    changed: {}\n    where: {}\n    select: {}\n    order_by: {}\n    limit: {}\n}}\n",
            self.id,
            self.world,
            render_list(&self.components.all),
            render_list(&self.components.any),
            render_list(&self.components.none),
            render_list(&self.components.changed),
            render_list(&predicates),
            render_list(&self.select),
            render_list(&orders),
            self.limit,
        )
    }

    pub fn compile(&self) -> Result<QueryManifest, CompileError> {
        let source = self.to_valang();
        let manifest = compile(&source, CompileOptions::query(LanguageProfile::Valle))?;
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
