use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GumptionScript {
    pub queries: Vec<GumptionQuery>,
    pub render: Option<RenderBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GumptionQuery {
    pub selector: Selector,
    pub operation: OperationBlock,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selector {
    pub target: Target,
    pub filters: Vec<Filter>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Entities,
    Facts,
    Mentions,
    Documents,
    Artifacts,
    Custom(String),
}

impl Target {
    pub fn as_str(&self) -> &str {
        match self {
            Target::Entities => "entities",
            Target::Facts => "facts",
            Target::Mentions => "mentions",
            Target::Documents => "documents",
            Target::Artifacts => "artifacts",
            Target::Custom(value) => value.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OperationBlock {
    Profile(ProfileOp),
    Facts(FactsOp),
    Mentions(MentionsOp),
    Flows(FlowsOp),
    Timeline(TimelineOp),
    Compare(CompareOp),
    Outliers(OutliersOp),
    Search(SearchOp),
}

impl OperationBlock {
    pub fn name(&self) -> &'static str {
        match self {
            OperationBlock::Profile(_) => "profile",
            OperationBlock::Facts(_) => "facts",
            OperationBlock::Mentions(_) => "mentions",
            OperationBlock::Flows(_) => "flows",
            OperationBlock::Timeline(_) => "timeline",
            OperationBlock::Compare(_) => "compare",
            OperationBlock::Outliers(_) => "outliers",
            OperationBlock::Search(_) => "search",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ProfileOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FactsOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MentionsOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FlowsOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TimelineOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OutliersOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SearchOp {
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompareOp {
    pub against: Selector,
    pub items: Vec<OpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OpItem {
    Filter(Filter),
    Assignment(Assignment),
    TimeRange(TimeRange),
    Sort(SortSpec),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub field: Path,
    pub op: Operator,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Operator {
    Eq,
    NotEq,
    Gt,
    Lt,
    Gte,
    Lte,
    Like,
    Regex,
    In,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assignment {
    pub key: Path,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeRange {
    pub field: Path,
    pub start: DateLiteral,
    pub end: DateLiteral,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SortSpec {
    pub field: Path,
    pub dir: SortDir,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SortDir {
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Path(pub Vec<String>);

impl Path {
    pub fn as_dotted(&self) -> String {
        self.0.join(".")
    }

    pub fn first(&self) -> Option<&str> {
        self.0.first().map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Path(Path),
    String(String),
    Number(f64),
    Bool(bool),
    Date(DateLiteral),
    List(Vec<Expr>),
    FunctionCall(FunctionCall),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DateLiteral(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub args: Vec<FunctionArg>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FunctionArg {
    Expr(Expr),
    Distinct(Path),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderBlock {
    pub assignments: Vec<Assignment>,
}
