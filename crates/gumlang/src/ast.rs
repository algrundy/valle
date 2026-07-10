use crate::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct GumFile {
    pub declarations: Vec<Declaration>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Declaration {
    StructuredSource(SourceDecl),
    UnstructuredSource(SourceDecl),
    Symbols(SourceDecl),
    Gazetteer(GazetteerDecl),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceDecl {
    pub alias: String,
    pub location: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GazetteerDecl {
    pub path: String,
    pub weight: f64,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Fact(GenericBlock),
    Query(GenericBlock),
    Search(GenericBlock),
    Compare(GenericBlock),
    View(GenericBlock),
    Flow(FlowBlock),
    Action(GenericBlock),
    Gumline(GenericBlock),
    Symbols(GenericBlock),
}

impl Block {
    pub fn name(&self) -> &str {
        match self {
            Self::Fact(v)
            | Self::Query(v)
            | Self::Search(v)
            | Self::Compare(v)
            | Self::View(v)
            | Self::Action(v)
            | Self::Gumline(v)
            | Self::Symbols(v) => &v.name,
            Self::Flow(v) => &v.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericBlock {
    pub kind: BlockKind,
    pub name: String,
    /// Exact block body, excluding the outer braces.
    /// Each block compiler can parse this with a dedicated Pest entry rule later.
    pub body: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Fact,
    Query,
    Search,
    Compare,
    View,
    Action,
    Gumline,
    Symbols,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlowBlock {
    pub name: String,
    pub fields: Vec<Field>,
    pub steps: Vec<FlowStep>,
    pub hooks: Vec<Hook>,
    pub span: Span,
}

impl FlowBlock {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|field| field.name == name).map(|field| &field.value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlowStep {
    pub name: String,
    pub fields: Vec<Field>,
    pub span: Span,
}

impl FlowStep {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|field| field.name == name).map(|field| &field.value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub value: Value,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Number(String),
    Duration(String),
    Boolean(bool),
    Identifier(String),
    Binding(String),
    Array(Vec<Value>),
    Object(Vec<Field>),
    Raw(String),
}

impl Value {
    pub fn as_identifier(&self) -> Option<&str> {
        match self {
            Self::Identifier(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hook {
    pub event: HookEvent,
    pub target_kind: String,
    pub target: String,
    pub condition: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookEvent {
    Complete,
    Failure,
    Success,
    Named(String),
}
