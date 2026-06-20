use crate::gumption::{
    LowerOptions,
    ast::{
        Expr, Filter, FunctionArg, FunctionCall, OpItem, Operator, Path, Selector, SortDir,
        SortSpec, TimeRange,
    },
    aux::lower::{
        selector_aux::selector_entity_ref_column,
        sql_aux::{qualified_table, quote_ident, quote_string, sql_expr, sql_field, sql_operator},
        vanilla::QueryParts,
    },
};

pub fn filter_to_sql(filter: &Filter, alias: &str, ctx: &mut QueryParts) -> anyhow::Result<String> {
    let column = sql_field(&filter.field, alias)?;
    filter_to_sql_with_column(filter, &column, alias, ctx)
}

pub fn filter_to_sql_with_column(
    filter: &Filter,
    column: &str,
    alias: &str,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    match filter.op {
        Operator::In => {
            let Expr::List(values) = &filter.value else {
                anyhow::bail!("IN requires list expression")
            };
            let values = values
                .iter()
                .map(|value| sql_expr(value, alias, ctx))
                .collect::<anyhow::Result<Vec<_>>>()?
                .join(", ");
            Ok(format!("{column} IN ({values})"))
        }
        Operator::Like => {
            let value = sql_expr(&filter.value, alias, ctx)?;
            Ok(format!(
                "positionCaseInsensitive(toString({column}), {value}) > 0"
            ))
        }
        Operator::Regex => {
            let value = sql_expr(&filter.value, alias, ctx)?;
            Ok(format!("match(toString({column}), {value})"))
        }
        _ => {
            let value = sql_expr(&filter.value, alias, ctx)?;
            Ok(format!("{column} {} {value}", sql_operator(&filter.op)))
        }
    }
}

pub fn json_filter(
    alias: &str,
    key: &str,
    filter: &Filter,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    // The JSON key is compiler-selected, not user-provided SQL. User values still bind as params.
    let column = format!(
        "JSONExtractString({alias}.properties_json, {})",
        quote_string(key)
    );
    filter_to_sql_with_column(filter, &column, alias, ctx)
}
pub fn filter_value_expr(items: &[OpItem], key: &str) -> anyhow::Result<Option<Expr>> {
    for item in items {
        let OpItem::Filter(filter) = item else {
            continue;
        };
        if filter.op == Operator::Eq && filter.field.as_dotted() == key {
            return Ok(Some(filter.value.clone()));
        }
    }
    Ok(None)
}

pub fn filter_value_path(items: &[OpItem], key: &str) -> anyhow::Result<Option<Path>> {
    let Some(expr) = filter_value_expr(items, key)? else {
        return Ok(None);
    };
    match expr {
        Expr::Path(path) => Ok(Some(path)),
        other => anyhow::bail!("{key} must be a path, got {other:?}"),
    }
}

pub fn filter_value_ident(items: &[OpItem], key: &str) -> anyhow::Result<Option<String>> {
    let Some(expr) = filter_value_expr(items, key)? else {
        return Ok(None);
    };
    match expr {
        Expr::Path(path) if path.0.len() == 1 => Ok(Some(path.0[0].clone())),
        Expr::String(value) => Ok(Some(value)),
        other => anyhow::bail!("{key} must be an identifier/string, got {other:?}"),
    }
}

pub fn filter_value_number(items: &[OpItem], key: &str) -> anyhow::Result<Option<f64>> {
    let Some(expr) = filter_value_expr(items, key)? else {
        return Ok(None);
    };
    match expr {
        Expr::Number(value) => Ok(Some(value)),
        other => anyhow::bail!("{key} must be a number, got {other:?}"),
    }
}

pub fn lower_entity_mention_exists_filter(
    filter: &Filter,
    options: &LowerOptions,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    let entity_ref = quote_ident(&options.mentions_entity_ref_column);

    let column = match filter.field.as_dotted().as_str() {
        "mention.source" => "m.`source`",
        "mention.surface_text" => "m.`surface_text`",
        "mention.confidence" | "link_confidence" => "m.`confidence`",
        "mention.document_id" => "m.`document_id`",
        other => anyhow::bail!("unsupported entity mention filter: {other}"),
    };

    let predicate = filter_to_sql_with_column(filter, column, "m", ctx)?;

    Ok(format!(
        "EXISTS (\n\
         SELECT 1\n\
         FROM `gumpla`.`mentions` AS m\n\
         WHERE m.{entity_ref} IS NOT NULL\n\
         AND m.{entity_ref} = e.`entity_id`\n\
         AND {predicate}\n\
         )"
    ))
}

pub fn lower_entity_fact_exists_filter(
    filter: &Filter,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    let column = match filter.field.as_dotted().as_str() {
        "fact.predicate" => "f.`predicate`",
        "fact.value_number" => "f.`value_number`",
        "fact.value_string" => "f.`value_string`",
        "fact.value_date" => "f.`value_date`",
        "fact.source" | "fact.source_id" => "f.`source_id`",
        other => anyhow::bail!("unsupported entity fact filter: {other}"),
    };

    let predicate = filter_to_sql_with_column(filter, column, "f", ctx)?;

    Ok(format!(
        "EXISTS (\n\
         SELECT 1\n\
         FROM `gumpla`.`facts` AS f\n\
         WHERE f.`subject_id` = e.`entity_id`\n\
         AND {predicate}\n\
         )"
    ))
}

pub fn topic_filter_to_sql(
    filter: &Filter,
    alias: &str,
    ctx: &mut QueryParts,
    options: &LowerOptions,
) -> anyhow::Result<String> {
    let entity_ref = selector_entity_ref_column(alias, options);
    let topic_table = qualified_table(&options.database, &options.topic_membership_table);
    let topic_predicate = filter_to_sql_with_column(filter, "etm.topic_id", alias, ctx)?;

    let exists = format!(
        "EXISTS (SELECT 1 FROM {topic_table} AS etm WHERE etm.entity_id = {entity_id} AND {topic_predicate})",
        entity_id = entity_ref.sql,
    );

    if entity_ref.nullable {
        Ok(format!("{} IS NOT NULL AND {exists}", entity_ref.sql))
    } else {
        Ok(exists)
    }
}

pub fn add_selector_filters(
    ctx: &mut QueryParts,
    selector: &Selector,
    alias: &str,
) -> anyhow::Result<()> {
    for filter in &selector.filters {
        let clause = filter_to_sql(filter, alias, ctx)?;
        ctx.where_clauses.push(clause);
    }
    Ok(())
}
