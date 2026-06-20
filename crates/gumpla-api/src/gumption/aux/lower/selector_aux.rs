use crate::gumption::{
    LowerOptions,
    ast::{Filter, OpItem, Selector, Target},
    aux::lower::{
        filter_aux::{
            add_selector_filters, filter_to_sql, filter_to_sql_with_column, json_filter,
            lower_entity_fact_exists_filter, lower_entity_mention_exists_filter,
            topic_filter_to_sql,
        },
        sql_aux::{
            find_limit, qualified_table, quote_ident, sort_to_sql, sql_expr, time_range_to_sql,
        },
        vanilla::{EntityRefColumn, QueryParts},
    },
};

pub fn add_entity_selector(
    ctx: &mut QueryParts,
    selector: &Selector,
    alias: &str,
    options: &LowerOptions,
) -> anyhow::Result<()> {
    match selector.target {
        Target::Entities => {
            // Facts and mentions don't always have all entity selector fields directly.
            // For V1, lower known selectors onto local columns and topic via EXISTS.
            for filter in &selector.filters {
                let key = filter.field.as_dotted();
                let clause = match key.as_str() {
                    "entity_type" => {
                        let column = selector_entity_type_column(alias);
                        filter_to_sql_with_column(filter, &column, alias, ctx)?
                    }
                    "topic" => topic_filter_to_sql(filter, alias, ctx, options)?,
                    "first_seen" | "first_observed_at" => filter_to_sql_with_column(
                        filter,
                        &format!("{alias}.observed_at"),
                        alias,
                        ctx,
                    )?,
                    "last_seen" | "last_observed_at" => filter_to_sql_with_column(
                        filter,
                        &format!("{alias}.observed_at"),
                        alias,
                        ctx,
                    )?,
                    "jurisdiction" => json_filter(alias, "jurisdiction", filter, ctx)?,
                    _ => filter_to_sql(filter, alias, ctx)?,
                };
                ctx.where_clauses.push(clause);
            }
            Ok(())
        }
        _ => add_selector_filters(ctx, selector, alias),
    }
}

pub fn selector_entity_type_column(alias: &str) -> String {
    match alias {
        "f" => "f.subject_type".to_string(),
        "m" => "m.entity_type".to_string(),
        "e" => "e.entity_type".to_string(),
        _ => format!("{alias}.entity_type"),
    }
}

pub fn lower_selector_as_entity_set(
    _label: &str,
    selector: &Selector,
    options: &LowerOptions,
    ctx: &mut QueryParts,
) -> anyhow::Result<String> {
    if selector.target != Target::Entities {
        anyhow::bail!("compare currently only supports `against entities {{ ... }}` selectors");
    }

    let mut where_clauses = Vec::new();

    for filter in &selector.filters {
        let key = filter.field.as_dotted();

        let clause = match key.as_str() {
            "entity_type" => filter_to_sql_with_column(filter, "e.`entity_type`", "e", ctx)?,

            "entity_id" => filter_to_sql_with_column(filter, "e.`entity_id`", "e", ctx)?,

            "name" => filter_to_sql_with_column(filter, "e.`name`", "e", ctx)?,

            "jurisdiction" => {
                let column = "JSONExtractString(e.properties_json, 'jurisdiction')";
                filter_to_sql_with_column(filter, column, "e", ctx)?
            }

            "topic" => {
                let topic_table =
                    qualified_table(&options.database, &options.topic_membership_table);

                let topic_predicate = filter_to_sql_with_column(filter, "etm.topic_id", "e", ctx)?;

                format!(
                    "EXISTS (\n\
                     SELECT 1\n\
                     FROM {topic_table} AS etm\n\
                     WHERE etm.entity_id = e.`entity_id`\n\
                     AND {topic_predicate}\n\
                     )"
                )
            }

            "fact.predicate" | "fact.value_number" | "fact.value_string" | "fact.value_date"
            | "fact.source" | "fact.source_id" => lower_entity_fact_exists_filter(filter, ctx)?,

            "mention.source"
            | "mention.surface_text"
            | "mention.confidence"
            | "link_confidence"
            | "mention.document_id" => lower_entity_mention_exists_filter(filter, options, ctx)?,

            _ => filter_to_sql(filter, "e", ctx)?,
        };

        where_clauses.push(clause);
    }

    let where_sql = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join("\n  AND "))
    };

    Ok(format!(
        "  SELECT DISTINCT e.`entity_id` AS id\n  FROM {entities}\n  {where_sql}",
        entities = table(options, "entities"),
    ))
}

pub fn selector_entity_ref_column(alias: &str, options: &LowerOptions) -> EntityRefColumn {
    let (column, nullable) = match alias {
        "f" => (options.facts_entity_ref_column.as_str(), false),
        "m" => (options.mentions_entity_ref_column.as_str(), true),
        "e" => (options.entities_entity_ref_column.as_str(), false),
        _ => ("entity_id", false),
    };

    EntityRefColumn {
        sql: format!("{alias}.{}", quote_ident(column)),
        nullable,
    }
}

pub fn add_op_items(
    ctx: &mut QueryParts,
    items: &[OpItem],
    alias: &str,
    options: &LowerOptions,
) -> anyhow::Result<()> {
    for item in items {
        match item {
            OpItem::Filter(filter) => {
                let key = filter.field.as_dotted();
                let clause = match key.as_str() {
                    "group_by" | "metric" | "interval" | "limit" | "threshold" | "method"
                    | "include" | "depth" | "relationships" => None,
                    "from_date" => {
                        let value = sql_expr(&filter.value, alias, ctx)?;
                        Some(format!(
                            "{alias}.observed_at >= parseDateTime64BestEffort({value})"
                        ))
                    }
                    "to_date" => {
                        let value = sql_expr(&filter.value, alias, ctx)?;
                        Some(format!(
                            "{alias}.observed_at <= parseDateTime64BestEffort({value})"
                        ))
                    }
                    _ => Some(filter_to_sql(filter, alias, ctx)?),
                };

                if let Some(clause) = clause {
                    ctx.where_clauses.push(clause);
                }
            }
            OpItem::Assignment(_) => {}
            OpItem::TimeRange(time_range) => {
                let clause = time_range_to_sql(time_range, alias, ctx)?;
                ctx.where_clauses.push(clause);
            }
            OpItem::Sort(sort) => ctx.order_by.push(sort_to_sql(sort, alias)?),
        }
    }

    if ctx.limit.is_none() {
        ctx.limit = Some(find_limit(items, options)?);
    }

    Ok(())
}

pub fn table(options: &LowerOptions, name: &str) -> String {
    format!(
        "{} AS {}",
        qualified_table(&options.database, name),
        alias_for_table(name)
    )
}

fn alias_for_table(name: &str) -> &'static str {
    match name {
        "facts" => "f",
        "mentions" => "m",
        "entities" => "e",
        "documents" => "d",
        "artifacts" => "a",
        _ => "t",
    }
}
