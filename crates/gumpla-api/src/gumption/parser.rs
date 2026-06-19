use anyhow::Context;
use pest::Parser;
use pest_derive::Parser;

use crate::gumption::ast::{
    Assignment, CompareOp, DateLiteral, Expr, FactsOp, Filter, FlowsOp, FunctionArg,
    FunctionCall, GumptionQuery, GumptionScript, MentionsOp, OpItem, OperationBlock, Operator,
    OutliersOp, Path, ProfileOp, RenderBlock, SearchOp, Selector, SortDir, SortSpec, Target,
    TimeRange, TimelineOp,
};

#[derive(Parser)]
#[grammar = "gumption/gumption.pest"]
struct GumptionParser;

pub fn parse_gumption_script(input: &str) -> anyhow::Result<GumptionScript> {
    let mut pairs = GumptionParser::parse(Rule::program, input)
        .with_context(|| format!("failed to parse Gumption script:\n{input}"))?;

    let program = pairs
        .next()
        .ok_or_else(|| anyhow::anyhow!("parser returned no program"))?;

    let mut queries = Vec::new();
    let mut render = None;

    for pair in program.into_inner() {
        match pair.as_rule() {
            Rule::query_statement => queries.push(parse_query_statement(pair)?),
            Rule::render_block => render = Some(parse_render_block(pair)?),
            Rule::EOI => {}
            other => anyhow::bail!("unexpected program rule: {other:?}"),
        }
    }

    Ok(GumptionScript { queries, render })
}

fn parse_query_statement(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<GumptionQuery> {
    let mut selector = None;
    let mut operation = None;

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::selector => selector = Some(parse_selector(inner)?),
            Rule::operation_block => operation = Some(parse_operation_block(inner)?),
            other => anyhow::bail!("unexpected query rule: {other:?}"),
        }
    }

    Ok(GumptionQuery {
        selector: selector.ok_or_else(|| anyhow::anyhow!("query missing selector"))?,
        operation: operation.ok_or_else(|| anyhow::anyhow!("query missing operation"))?,
    })
}

fn parse_selector(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Selector> {
    let mut target = None;
    let mut filters = Vec::new();

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::target => target = Some(parse_target(inner.as_str())),
            Rule::filter_line => filters.push(parse_filter_line(inner)?),
            other => anyhow::bail!("unexpected selector rule: {other:?}"),
        }
    }

    Ok(Selector {
        target: target.ok_or_else(|| anyhow::anyhow!("selector missing target"))?,
        filters,
    })
}

fn parse_operation_block(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<OperationBlock> {
    let mut name = None;
    let mut items = Vec::new();
    let mut against = None;

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::operation_name => name = Some(inner.as_str().to_string()),
            Rule::operation_item => parse_operation_item(inner, &mut items, &mut against)?,
            other => anyhow::bail!("unexpected operation rule: {other:?}"),
        }
    }

    let name = name.ok_or_else(|| anyhow::anyhow!("operation missing name"))?;
    match name.as_str() {
        "profile" => Ok(OperationBlock::Profile(ProfileOp { items })),
        "facts" => Ok(OperationBlock::Facts(FactsOp { items })),
        "mentions" => Ok(OperationBlock::Mentions(MentionsOp { items })),
        "flows" => Ok(OperationBlock::Flows(FlowsOp { items })),
        "timeline" => Ok(OperationBlock::Timeline(TimelineOp { items })),
        "outliers" => Ok(OperationBlock::Outliers(OutliersOp { items })),
        "search" => Ok(OperationBlock::Search(SearchOp { items })),
        "compare" => Ok(OperationBlock::Compare(CompareOp {
            against: against.ok_or_else(|| anyhow::anyhow!("compare requires `against <target> {{ ... }}`"))?,
            items,
        })),
        other => anyhow::bail!("unsupported operation: {other}"),
    }
}

fn parse_operation_item(
    pair: pest::iterators::Pair<Rule>,
    items: &mut Vec<OpItem>,
    against: &mut Option<Selector>,
) -> anyhow::Result<()> {
    let inner = pair
        .into_inner()
        .next()
        .ok_or_else(|| anyhow::anyhow!("empty operation item"))?;

    match inner.as_rule() {
        Rule::against_block => {
            *against = Some(parse_against_block(inner)?);
            Ok(())
        }
        Rule::filter_line => {
            items.push(OpItem::Filter(parse_filter_line(inner)?));
            Ok(())
        }
        Rule::assignment => {
            items.push(OpItem::Assignment(parse_assignment(inner)?));
            Ok(())
        }
        Rule::time_range => {
            items.push(OpItem::TimeRange(parse_time_range(inner)?));
            Ok(())
        }
        Rule::sort_assignment => {
            items.push(OpItem::Sort(parse_sort_assignment(inner)?));
            Ok(())
        }
        other => anyhow::bail!("unexpected operation item rule: {other:?}"),
    }
}

fn parse_against_block(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Selector> {
    let mut target = None;
    let mut filters = Vec::new();

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::target => target = Some(parse_target(inner.as_str())),
            Rule::filter_line => filters.push(parse_filter_line(inner)?),
            other => anyhow::bail!("unexpected against rule: {other:?}"),
        }
    }

    Ok(Selector {
        target: target.ok_or_else(|| anyhow::anyhow!("against missing target"))?,
        filters,
    })
}

fn parse_render_block(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<RenderBlock> {
    let mut assignments = Vec::new();
    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::assignment => assignments.push(parse_assignment(inner)?),
            other => anyhow::bail!("unexpected render rule: {other:?}"),
        }
    }
    Ok(RenderBlock { assignments })
}

fn parse_filter_line(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Filter> {
    for inner in pair.into_inner() {
        if inner.as_rule() == Rule::filter {
            return parse_filter(inner);
        }
    }
    anyhow::bail!("filter line missing filter")
}

fn parse_filter(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Filter> {
    let mut field = None;
    let mut op = None;
    let mut value = None;

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::path if field.is_none() => field = Some(parse_path(inner)),
            Rule::operator => op = Some(parse_operator(inner.as_str())?),
            Rule::expr => value = Some(parse_expr(inner)?),
            other => anyhow::bail!("unexpected filter rule: {other:?}"),
        }
    }

    Ok(Filter {
        field: field.ok_or_else(|| anyhow::anyhow!("filter missing field"))?,
        op: op.ok_or_else(|| anyhow::anyhow!("filter missing operator"))?,
        value: value.ok_or_else(|| anyhow::anyhow!("filter missing value"))?,
    })
}

fn parse_assignment(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Assignment> {
    let mut key = None;
    let mut value = None;

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::path if key.is_none() => key = Some(parse_path(inner)),
            Rule::expr => value = Some(parse_expr(inner)?),
            other => anyhow::bail!("unexpected assignment rule: {other:?}"),
        }
    }

    Ok(Assignment {
        key: key.ok_or_else(|| anyhow::anyhow!("assignment missing key"))?,
        value: value.ok_or_else(|| anyhow::anyhow!("assignment missing value"))?,
    })
}

fn parse_time_range(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<TimeRange> {
    let mut field = None;
    let mut dates = Vec::new();

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::path => field = Some(parse_path(inner)),
            Rule::date => dates.push(DateLiteral(inner.as_str().to_string())),
            other => anyhow::bail!("unexpected time range rule: {other:?}"),
        }
    }

    if dates.len() != 2 {
        anyhow::bail!("time range requires start and end dates");
    }

    Ok(TimeRange {
        field: field.ok_or_else(|| anyhow::anyhow!("time range missing field"))?,
        start: dates[0].clone(),
        end: dates[1].clone(),
    })
}

fn parse_sort_assignment(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<SortSpec> {
    let mut field = None;
    let mut dir = None;

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::path => field = Some(parse_path(inner)),
            Rule::sort_dir => dir = Some(parse_sort_dir(inner.as_str())?),
            other => anyhow::bail!("unexpected sort rule: {other:?}"),
        }
    }

    Ok(SortSpec {
        field: field.ok_or_else(|| anyhow::anyhow!("sort missing field"))?,
        dir: dir.ok_or_else(|| anyhow::anyhow!("sort missing direction"))?,
    })
}

fn parse_expr(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Expr> {
    let inner = if pair.as_rule() == Rule::expr {
        pair.into_inner()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty expression"))?
    } else {
        pair
    };

    match inner.as_rule() {
        Rule::quoted_string => Ok(Expr::String(unquote(inner.as_str()))),
        Rule::date => Ok(Expr::Date(DateLiteral(inner.as_str().to_string()))),
        Rule::number => Ok(Expr::Number(inner.as_str().parse()?)),
        Rule::boolean => Ok(Expr::Bool(inner.as_str() == "true")),
        Rule::path => Ok(Expr::Path(parse_path(inner))),
        Rule::list => Ok(Expr::List(parse_expr_list(inner)?)),
        Rule::function_call => Ok(Expr::FunctionCall(parse_function_call(inner)?)),
        other => anyhow::bail!("unexpected expression rule: {other:?}"),
    }
}

fn parse_expr_list(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Vec<Expr>> {
    let mut items = Vec::new();
    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::expr => items.push(parse_expr(inner)?),
            other => anyhow::bail!("unexpected list rule: {other:?}"),
        }
    }
    Ok(items)
}

fn parse_function_call(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<FunctionCall> {
    let mut name = None;
    let mut args = Vec::new();

    for inner in pair.into_inner() {
        match inner.as_rule() {
            Rule::ident => name = Some(inner.as_str().to_string()),
            Rule::function_args => args = parse_function_args(inner)?,
            other => anyhow::bail!("unexpected function call rule: {other:?}"),
        }
    }

    Ok(FunctionCall {
        name: name.ok_or_else(|| anyhow::anyhow!("function call missing name"))?,
        args,
    })
}

fn parse_function_args(pair: pest::iterators::Pair<Rule>) -> anyhow::Result<Vec<FunctionArg>> {
    let mut args = Vec::new();
    for inner in pair.into_inner() {
        if inner.as_rule() != Rule::function_arg {
            anyhow::bail!("unexpected function args rule: {:?}", inner.as_rule());
        }
        let arg = inner
            .into_inner()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty function arg"))?;
        match arg.as_rule() {
            Rule::distinct_arg => {
                let path = arg
                    .into_inner()
                    .find(|p| p.as_rule() == Rule::path)
                    .ok_or_else(|| anyhow::anyhow!("distinct missing path"))?;
                args.push(FunctionArg::Distinct(parse_path(path)));
            }
            Rule::expr => args.push(FunctionArg::Expr(parse_expr(arg)?)),
            other => anyhow::bail!("unexpected function arg rule: {other:?}"),
        }
    }
    Ok(args)
}

fn parse_target(raw: &str) -> Target {
    match raw {
        "entities" => Target::Entities,
        "facts" => Target::Facts,
        "mentions" => Target::Mentions,
        "documents" => Target::Documents,
        "artifacts" => Target::Artifacts,
        other => Target::Custom(other.to_string()),
    }
}

fn parse_operator(raw: &str) -> anyhow::Result<Operator> {
    match raw {
        "=" => Ok(Operator::Eq),
        "!=" => Ok(Operator::NotEq),
        ">" => Ok(Operator::Gt),
        "<" => Ok(Operator::Lt),
        ">=" => Ok(Operator::Gte),
        "<=" => Ok(Operator::Lte),
        "~" => Ok(Operator::Like),
        "#" => Ok(Operator::Regex),
        "in" => Ok(Operator::In),
        _ => anyhow::bail!("unknown operator: {raw}"),
    }
}

fn parse_sort_dir(raw: &str) -> anyhow::Result<SortDir> {
    match raw {
        "asc" => Ok(SortDir::Asc),
        "desc" => Ok(SortDir::Desc),
        _ => anyhow::bail!("unknown sort direction: {raw}"),
    }
}

fn parse_path(pair: pest::iterators::Pair<Rule>) -> Path {
    Path(pair.as_str().split('.').map(ToOwned::to_owned).collect())
}

fn unquote(raw: &str) -> String {
    raw.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(raw)
        .replace("\\\"", "\"")
}
