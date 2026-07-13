use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{Block, BlockKind, Declaration, FlowBlock, GumFile};
use crate::{ParseError, Span};

/// Stable compiler-facing representation of one Gumlang source file.
///
/// The parser AST preserves source syntax. `ProgramIr` is the boundary consumed
/// by component code generation, manifest tooling, and capability analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramIr {
    pub sources: BTreeMap<String, SourceIr>,
    pub gazetteers: Vec<GazetteerIr>,
    pub components: Vec<ComponentIr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIr {
    pub alias: String,
    pub kind: SourceKind,
    pub location: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    Structured,
    Unstructured,
    Symbols,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GazetteerIr {
    pub path: String,
    pub weight: f64,
    pub span: Span,
}

/// One Gumlang block becomes one immutable component plan.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentIr {
    pub id: ComponentId,
    pub kind: ComponentKind,
    pub capabilities: BTreeSet<Capability>,
    pub plan: ComponentPlan,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComponentId(String);

impl ComponentId {
    pub fn parse(value: impl Into<String>, span: Span) -> Result<Self, ParseError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ParseError::new("component name cannot be empty", span));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComponentKind {
    Fact,
    Query,
    Search,
    Compare,
    View,
    Flow,
    Action,
    Gumline,
    Symbols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    ComposeFacts,
    ManageViews,
    QueryStructuredData,
    SearchDocuments,
    RunBrowserFlow,
    RunExternalAction,
    ResolveComponents,
}

/// Typed component envelope. Generic bodies remain explicit source fragments
/// until their dedicated block compiler lowers them into a typed plan.
#[derive(Debug, Clone, PartialEq)]
pub enum ComponentPlan {
    Pending(PendingPlan),
    Flow(FlowPlan),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingPlan {
    pub body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlowPlan {
    pub flow: FlowBlock,
}

pub fn lower_file(file: GumFile) -> Result<ProgramIr, ParseError> {
    let mut sources = BTreeMap::new();
    let mut gazetteers = Vec::new();

    for declaration in file.declarations {
        match declaration {
            Declaration::StructuredSource(source) => {
                insert_source(&mut sources, source.alias, SourceKind::Structured, source.location, source.span)?;
            }
            Declaration::UnstructuredSource(source) => {
                insert_source(&mut sources, source.alias, SourceKind::Unstructured, source.location, source.span)?;
            }
            Declaration::Symbols(source) => {
                insert_source(&mut sources, source.alias, SourceKind::Symbols, source.location, source.span)?;
            }
            Declaration::Gazetteer(gazetteer) => {
                if !(0.0..=1.0).contains(&gazetteer.weight) {
                    return Err(ParseError::new("gazetteer weight must be between 0.0 and 1.0", gazetteer.span));
                }
                gazetteers.push(GazetteerIr {
                    path: gazetteer.path,
                    weight: gazetteer.weight,
                    span: gazetteer.span,
                });
            }
        }
    }

    let mut seen_components = BTreeSet::new();
    let mut components = Vec::with_capacity(file.blocks.len());

    for block in file.blocks {
        let component = lower_block(block)?;
        if !seen_components.insert(component.id.clone()) {
            return Err(ParseError::new(
                format!("duplicate component name `{}`", component.id.as_str()),
                component.span,
            ));
        }
        components.push(component);
    }

    Ok(ProgramIr { sources, gazetteers, components })
}

fn insert_source(
    sources: &mut BTreeMap<String, SourceIr>,
    alias: String,
    kind: SourceKind,
    location: String,
    span: Span,
) -> Result<(), ParseError> {
    if sources.contains_key(&alias) {
        return Err(ParseError::new(format!("duplicate source alias `{alias}`"), span));
    }

    sources.insert(
        alias.clone(),
        SourceIr { alias, kind, location, span },
    );
    Ok(())
}

fn lower_block(block: Block) -> Result<ComponentIr, ParseError> {
    match block {
        Block::Flow(flow) => lower_flow(flow),
        Block::Fact(block) => lower_pending(block.name, ComponentKind::Fact, block.body, block.span),
        Block::Query(block) => lower_pending(block.name, ComponentKind::Query, block.body, block.span),
        Block::Search(block) => lower_pending(block.name, ComponentKind::Search, block.body, block.span),
        Block::Compare(block) => lower_pending(block.name, ComponentKind::Compare, block.body, block.span),
        Block::View(block) => lower_pending(block.name, ComponentKind::View, block.body, block.span),
        Block::Action(block) => lower_pending(block.name, ComponentKind::Action, block.body, block.span),
        Block::Gumline(block) => lower_pending(block.name, ComponentKind::Gumline, block.body, block.span),
        Block::Symbols(block) => {
            let name = if block.name.is_empty() { "symbols".to_owned() } else { block.name };
            lower_pending(name, ComponentKind::Symbols, block.body, block.span)
        }
    }
}

fn lower_pending(
    name: String,
    kind: ComponentKind,
    body: String,
    span: Span,
) -> Result<ComponentIr, ParseError> {
    let id = ComponentId::parse(name, span)?;
    Ok(ComponentIr {
        id,
        kind,
        capabilities: capabilities_for(kind),
        plan: ComponentPlan::Pending(PendingPlan { body }),
        span,
    })
}

fn lower_flow(flow: FlowBlock) -> Result<ComponentIr, ParseError> {
    let span = flow.span;
    let id = ComponentId::parse(flow.name.clone(), span)?;

    if flow.steps.is_empty() {
        return Err(ParseError::new("flow component must contain at least one step", span));
    }

    let mut step_names = BTreeSet::new();
    for step in &flow.steps {
        if !step_names.insert(step.name.as_str()) {
            return Err(ParseError::new(format!("duplicate flow step `{}`", step.name), step.span));
        }
    }

    Ok(ComponentIr {
        id,
        kind: ComponentKind::Flow,
        capabilities: capabilities_for(ComponentKind::Flow),
        plan: ComponentPlan::Flow(FlowPlan { flow }),
        span,
    })
}

fn capabilities_for(kind: ComponentKind) -> BTreeSet<Capability> {
    use Capability::*;

    match kind {
        ComponentKind::Fact => [ComposeFacts].into_iter().collect(),
        ComponentKind::View => [ManageViews].into_iter().collect(),
        ComponentKind::Query | ComponentKind::Compare => [QueryStructuredData].into_iter().collect(),
        ComponentKind::Search => [SearchDocuments].into_iter().collect(),
        ComponentKind::Flow => [RunBrowserFlow].into_iter().collect(),
        ComponentKind::Action => [RunExternalAction].into_iter().collect(),
        ComponentKind::Gumline => [ResolveComponents].into_iter().collect(),
        ComponentKind::Symbols => BTreeSet::new(),
    }
}

impl From<BlockKind> for ComponentKind {
    fn from(value: BlockKind) -> Self {
        match value {
            BlockKind::Fact => Self::Fact,
            BlockKind::Query => Self::Query,
            BlockKind::Search => Self::Search,
            BlockKind::Compare => Self::Compare,
            BlockKind::View => Self::View,
            BlockKind::Action => Self::Action,
            BlockKind::Gumline => Self::Gumline,
            BlockKind::Symbols => Self::Symbols,
        }
    }
}
