use crate::gumption::{
    LowerOptions,
    ast::{Expr, FunctionArg, FunctionCall, OpItem, Operator, Path, SortDir, SortSpec, TimeRange},
    aux::lower::{filter_aux::filter_value_number, vanilla::QueryParts},
};

pub fn time_range_to_sql(
    time_range: &TimeRange,
    alias: &str,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    let field = sql_field(&time_range.field, alias)?;
    let start = ctx.bind_string(time_range.start.0.clone());
    let end = ctx.bind_string(time_range.end.0.clone());
    Ok(format!(
        "{field} BETWEEN parseDateTime64BestEffort({start}) AND parseDateTime64BestEffort({end})"
    ))
}

pub fn sort_to_sql(sort: &SortSpec, alias: &str) -> anyhow::Result<String> {
    let field = if sort.field.as_dotted() == "metric" {
        "metric".to_string()
    } else {
        sql_field(&sort.field, alias)?
    };
    let dir = match sort.dir {
        SortDir::Asc => "ASC",
        SortDir::Desc => "DESC",
    };
    Ok(format!("{field} {dir}"))
}

pub fn sql_field(path: &Path, alias: &str) -> anyhow::Result<String> {
    let dotted = path.as_dotted();
    if dotted == "metric" || dotted == "count" || dotted == "bucket" || dotted == "zscore" {
        return Ok(dotted);
    }

    let local = match dotted.as_str() {
        "fact.value_number" => "value_number",
        "fact.value_string" => "value_string",
        "fact.value_date" => "value_date",
        "fact.predicate" => "predicate",
        "mention.source" => "source",
        "mention.confidence" | "link_confidence" => "confidence",
        other => other,
    };

    if local.contains('.') {
        // Unknown dotted fields become JSON property lookups for now.
        let mut parts = local.split('.');
        let first = parts.next().unwrap_or_default();
        let rest = parts.collect::<Vec<_>>().join(".");
        if first == "properties" && !rest.is_empty() {
            return Ok(format!(
                "JSONExtractString({alias}.properties_json, {})",
                quote_string(&rest)
            ));
        }
    }

    Ok(format!("{alias}.{}", quote_ident(local)))
}

pub fn sql_expr(expr: &Expr, alias: &str, ctx: &mut QueryParts) -> anyhow::Result<String> {
    match expr {
        Expr::Path(path) => {
            if path.0.len() == 1 {
                // Bare identifiers in value position are domain values, not SQL identifiers.
                // Example: topic = pca_provider -> topic = {p0:String}
                Ok(ctx.bind_string(path.0[0].clone()))
            } else {
                sql_field(path, alias)
            }
        }
        Expr::String(value) => Ok(ctx.bind_string(value.clone())),
        Expr::Number(value) => Ok(ctx.bind_float64(*value)),
        Expr::Bool(value) => Ok(ctx.bind_bool(*value)),
        Expr::Date(value) => Ok(ctx.bind_string(value.0.clone())),
        Expr::List(_) => anyhow::bail!("list expression cannot be used as scalar SQL expression"),
        Expr::FunctionCall(call) => sql_function_call(call, alias, ctx),
    }
}

pub fn sql_function_call(
    call: &FunctionCall,
    alias: &str,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    let allowed = [
        "count",
        "sum",
        "avg",
        "min",
        "max",
        "uniq",
        "uniqExact",
        "median",
    ];
    if !allowed.contains(&call.name.as_str()) {
        anyhow::bail!("unsupported function in Gumption lowering: {}", call.name);
    }

    let args = call
        .args
        .iter()
        .map(|arg| match arg {
            FunctionArg::Expr(Expr::Path(path)) => sql_field(path, alias),
            FunctionArg::Expr(expr) => sql_expr(expr, alias, ctx),
            FunctionArg::Distinct(path) => Ok(format!("DISTINCT {}", sql_field(path, alias)?)),
        })
        .collect::<anyhow::Result<Vec<_>>>()?
        .join(", ");

    Ok(format!("{}({})", call.name, args))
}

pub fn sql_operator(op: &Operator) -> &'static str {
    match op {
        Operator::Eq => "=",
        Operator::NotEq => "!=",
        Operator::Gt => ">",
        Operator::Lt => "<",
        Operator::Gte => ">=",
        Operator::Lte => "<=",
        Operator::Like => "LIKE",
        Operator::Regex => "match",
        Operator::In => "IN",
    }
}

pub fn sql_compare_key(path: &Path) -> anyhow::Result<String> {
    match path.as_dotted().as_str() {
        "subject_id" | "entity_id" | "id" => Ok("entity_id".to_string()),
        other => anyhow::bail!("compare by={other} is not supported yet; use subject_id/entity_id"),
    }
}

pub fn qualified_table(database: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(database), quote_ident(name))
}

pub fn quote_ident(value: &str) -> String {
    format!("`{}`", value.replace('`', "``"))
}

pub fn quote_string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub fn find_limit(items: &[OpItem], options: &LowerOptions) -> anyhow::Result<u64> {
    let mut limit = options.default_limit;
    if let Some(value) = filter_value_number(items, "limit")? {
        if value < 0.0 {
            anyhow::bail!("limit cannot be negative")
        }
        limit = value as u64;
    }
    Ok(limit.min(options.max_limit))
}

pub fn time_bucket_expr(interval: &str, field: &str) -> anyhow::Result<String> {
    match interval {
        "year" => Ok(format!("toStartOfYear({field})")),
        "quarter" => Ok(format!("toStartOfQuarter({field})")),
        "month" => Ok(format!("toStartOfMonth({field})")),
        "week" => Ok(format!("toStartOfWeek({field})")),
        "day" => Ok(format!("toDate({field})")),
        other => anyhow::bail!("unsupported timeline interval: {other}"),
    }
}
