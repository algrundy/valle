use std::collections::HashSet;

use crate::gumption::ast::{
    Assignment, CompareOp, Expr, Filter, FunctionArg, OpItem, OperationBlock, Operator, Path,
    Selector, SortSpec, TimeRange,
};
use crate::gumption::ast::GumptionScript;

const MAX_STRING_LITERAL_LEN: usize = 8_192;
const MAX_REGEX_LITERAL_LEN: usize = 2_048;

pub fn validate_gumption(script: &GumptionScript) -> anyhow::Result<()> {
    if script.queries.is_empty() {
        anyhow::bail!("Gumption script must contain at least one query");
    }

    for query in &script.queries {
        validate_selector(&query.selector)?;
        validate_operation(&query.operation)?;
    }

    if let Some(render) = &script.render {
        validate_assignments("render", &render.assignments)?;
    }

    Ok(())
}

fn validate_selector(selector: &Selector) -> anyhow::Result<()> {
    for filter in &selector.filters {
        validate_filter("selector", filter)?;
    }
    Ok(())
}

fn validate_operation(operation: &OperationBlock) -> anyhow::Result<()> {
    match operation {
        OperationBlock::Profile(op) => validate_items("profile", &op.items),
        OperationBlock::Facts(op) => validate_items("facts", &op.items),
        OperationBlock::Mentions(op) => validate_items("mentions", &op.items),
        OperationBlock::Flows(op) => validate_items("flows", &op.items),
        OperationBlock::Timeline(op) => validate_items("timeline", &op.items),
        OperationBlock::Outliers(op) => validate_items("outliers", &op.items),
        OperationBlock::Search(op) => validate_items("search", &op.items),
        OperationBlock::Compare(op) => validate_compare(op),
    }
}

fn validate_compare(op: &CompareOp) -> anyhow::Result<()> {
    validate_selector(&op.against)?;
    validate_items("compare", &op.items)
}

fn validate_items(label: &str, items: &[OpItem]) -> anyhow::Result<()> {
    for item in items {
        match item {
            OpItem::Filter(filter) => validate_filter(label, filter)?,
            OpItem::Assignment(assignment) => validate_assignment(label, assignment)?,
            OpItem::TimeRange(time_range) => validate_time_range(label, time_range)?,
            OpItem::Sort(sort) => validate_sort(label, sort)?,
        }
    }
    Ok(())
}

fn validate_filter(label: &str, filter: &Filter) -> anyhow::Result<()> {
    validate_path(label, &filter.field)?;
    validate_expr(&filter.value)?;

    match (&filter.op, &filter.value) {
        (Operator::In, Expr::List(_)) => Ok(()),
        (Operator::In, _) => anyhow::bail!("{label} `in` requires a list value"),
        (Operator::Like, Expr::String(value)) => validate_search_literal(label, "~", value, MAX_STRING_LITERAL_LEN),
        (Operator::Regex, Expr::String(value)) => validate_search_literal(label, "#", value, MAX_REGEX_LITERAL_LEN),
        (Operator::Like, _) => anyhow::bail!("{label} `~` requires a string value"),
        (Operator::Regex, _) => anyhow::bail!("{label} `#` requires a string value"),
        _ => Ok(()),
    }
}

fn validate_assignment(label: &str, assignment: &Assignment) -> anyhow::Result<()> {
    validate_path(label, &assignment.key)?;
    validate_expr(&assignment.value)
}

fn validate_time_range(label: &str, time_range: &TimeRange) -> anyhow::Result<()> {
    validate_path(label, &time_range.field)?;
    if time_range.start.0 > time_range.end.0 {
        anyhow::bail!("{label} time range starts after it ends");
    }
    Ok(())
}

fn validate_sort(label: &str, sort: &SortSpec) -> anyhow::Result<()> {
    validate_path(label, &sort.field)
}

fn validate_assignments(label: &str, assignments: &[Assignment]) -> anyhow::Result<()> {
    let mut keys = HashSet::new();
    for assignment in assignments {
        let key = assignment.key.as_dotted();
        if !keys.insert(key.clone()) {
            anyhow::bail!("duplicate {label} assignment: {key}");
        }
        validate_assignment(label, assignment)?;
    }
    Ok(())
}

fn validate_expr(expr: &Expr) -> anyhow::Result<()> {
    match expr {
        Expr::Path(path) => validate_path("expression", path),
        Expr::String(value) => validate_string_literal(value),
        Expr::Number(_) | Expr::Bool(_) | Expr::Date(_) => Ok(()),
        Expr::List(items) => {
            for item in items {
                validate_expr(item)?;
            }
            Ok(())
        }
        Expr::FunctionCall(call) => {
            validate_identifier("function", &call.name)?;
            for arg in &call.args {
                match arg {
                    FunctionArg::Expr(expr) => validate_expr(expr)?,
                    FunctionArg::Distinct(path) => validate_path("distinct", path)?,
                }
            }
            Ok(())
        }
    }
}

fn validate_string_literal(value: &str) -> anyhow::Result<()> {
    validate_search_literal("string", "literal", value, MAX_STRING_LITERAL_LEN)
}

fn validate_search_literal(
    label: &str,
    operator: &str,
    value: &str,
    max_len: usize,
) -> anyhow::Result<()> {
    if value.len() > max_len {
        anyhow::bail!(
            "{label} {operator} literal is too long: {} bytes; max is {max_len}",
            value.len()
        );
    }

    // This is not SQL injection protection. SQL safety comes from ClickHouse
    // placeholders in lower.rs. This check only rejects control bytes that make
    // logs, diagnostics, or downstream regex engines uglier than they need to be.
    if value.chars().any(|ch| ch == '\0' || (ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t')) {
        anyhow::bail!("{label} {operator} literal contains unsupported control characters");
    }

    Ok(())
}

fn validate_path(label: &str, path: &Path) -> anyhow::Result<()> {
    if path.0.is_empty() {
        anyhow::bail!("{label} path cannot be empty");
    }
    for segment in &path.0 {
        validate_identifier(label, segment)?;
    }
    Ok(())
}

fn validate_identifier(label: &str, value: &str) -> anyhow::Result<()> {
    if value.trim().is_empty() {
        anyhow::bail!("{label} cannot be empty");
    }
    let mut chars = value.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_') {
        anyhow::bail!("{label} must start with a letter or underscore: {value}");
    }
    for ch in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            anyhow::bail!("{label} contains invalid character `{ch}`: {value}");
        }
    }
    Ok(())
}
