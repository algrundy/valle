use crate::gumption::{
    ClickHouseQuery, LowerOptions,
    ast::{Expr, Filter, OpItem, Path, Selector, Target},
    aux::lower::{
        filter_aux::{
            add_selector_filters, filter_to_sql, filter_to_sql_with_column, filter_value_expr,
            filter_value_ident, filter_value_number, filter_value_path, json_filter,
        },
        selector_aux::{add_entity_selector, add_op_items, lower_selector_as_entity_set, table},
        sql_aux::{
            find_limit, sort_to_sql, sql_compare_key, sql_expr, sql_field, time_bucket_expr,
            time_range_to_sql,
        },
        vanilla::QueryParts,
    },
};

pub fn lower_profile_query(
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(table(options, "entities"));
    add_selector_filters(&mut ctx, selector, "e")?;
    add_op_items(&mut ctx, items, "e", options)?;

    Ok(ClickHouseQuery {
        label: "profile".to_string(),
        sql: ctx.finish("e.*".to_string()),
        params: ctx.params,
    })
}

pub fn lower_compare_query(
    left_selector: &Selector,
    op: &crate::gumption::ast::CompareOp,
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(String::new());

    let by =
        filter_value_path(&op.items, "by")?.unwrap_or_else(|| Path(vec!["subject_id".to_string()]));

    let limit = find_limit(&op.items, options)?;

    let emits = filter_value_expr(&op.items, "emit")?
        .unwrap_or_else(|| Expr::List(vec![Expr::Path(Path(vec!["shared".to_string()]))]));

    let emit_values = match emits {
        Expr::List(values) => values
            .into_iter()
            .map(|expr| match expr {
                Expr::Path(path) if path.0.len() == 1 => Ok(path.0[0].clone()),
                Expr::String(value) => Ok(value),
                other => {
                    anyhow::bail!("compare emit values must be identifiers/strings, got {other:?}")
                }
            })
            .collect::<anyhow::Result<Vec<_>>>()?,

        Expr::Path(path) if path.0.len() == 1 => vec![path.0[0].clone()],
        Expr::String(value) => vec![value],

        other => anyhow::bail!("compare emit must be identifier/string/list, got {other:?}"),
    };

    let left = lower_selector_as_entity_set("left_set", left_selector, options, &mut ctx)?;
    let right = lower_selector_as_entity_set("right_set", &op.against, options, &mut ctx)?;

    let key = sql_compare_key(&by)?;

    let mut branches = Vec::new();

    for emit in emit_values {
        match emit.as_str() {
            "shared" => branches.push(format!(
                "SELECT 'shared' AS compare_bucket, l.id AS id\n\
                 FROM left_set AS l\n\
                 INNER JOIN right_set AS r ON l.id = r.id"
            )),

            "left_only" | "only_left" => branches.push(format!(
                "SELECT 'left_only' AS compare_bucket, l.id AS id\n\
                 FROM left_set AS l\n\
                 LEFT JOIN right_set AS r ON l.id = r.id\n\
                 WHERE r.id IS NULL"
            )),

            "right_only" | "only_right" => branches.push(format!(
                "SELECT 'right_only' AS compare_bucket, r.id AS id\n\
                 FROM right_set AS r\n\
                 LEFT JOIN left_set AS l ON r.id = l.id\n\
                 WHERE l.id IS NULL"
            )),

            "only_in_each" => {
                branches.push(format!(
                    "SELECT 'left_only' AS compare_bucket, l.id AS id\n\
                     FROM left_set AS l\n\
                     LEFT JOIN right_set AS r ON l.id = r.id\n\
                     WHERE r.id IS NULL"
                ));

                branches.push(format!(
                    "SELECT 'right_only' AS compare_bucket, r.id AS id\n\
                     FROM right_set AS r\n\
                     LEFT JOIN left_set AS l ON r.id = l.id\n\
                     WHERE l.id IS NULL"
                ));
            }

            other => anyhow::bail!("unsupported compare emit: {other}"),
        }
    }

    let body = branches.join("\nUNION ALL\n");

    let sql = format!(
        "WITH\n\
         left_set AS (\n{left}\n\
         ),\n\
         right_set AS (\n{right}\n\
         )\n\
         SELECT compare_bucket, id\n\
         FROM (\n{body}\n\
         )\n\
         ORDER BY compare_bucket ASC, id ASC\n\
         LIMIT {limit}"
    );

    Ok(ClickHouseQuery {
        label: format!("compare_by_{}", key),
        sql,
        params: ctx.params,
    })
}

pub fn lower_outliers_query(
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    // V1 outliers are intentionally simple: aggregate metric by subject and return rows
    // above an average + N standard deviations threshold. This keeps it ClickHouse-native
    // without adding another planner layer.
    let threshold = filter_value_number(items, "threshold")?.unwrap_or(2.5);
    let predicate = filter_value_expr(items, "predicate")?;
    let metric = filter_value_expr(items, "metric")?
        .unwrap_or_else(|| Expr::Path(Path(vec!["value_number".to_string()])));

    let mut base = QueryParts::new(table(options, "facts"));
    add_entity_selector(&mut base, selector, "f", options)?;
    add_op_items(&mut base, items, "f", options)?;

    if let Some(predicate) = predicate {
        let predicate_sql = sql_expr(&predicate, "f", &mut base)?;
        base.where_clauses
            .push(format!("f.predicate = {predicate_sql}"));
    }

    let metric_sql = sql_expr(&metric, "f", &mut base)?;
    let threshold_sql = base.bind_float64(threshold);
    let where_sql = base.where_sql();
    let limit = find_limit(items, options)?;

    let sql = format!(
        "WITH grouped AS (\n  SELECT f.subject_id, sum({metric_sql}) AS metric\n  FROM {from}\n  {where_sql}\n  GROUP BY f.subject_id\n), stats AS (\n  SELECT avg(metric) AS avg_metric, stddevPop(metric) AS std_metric FROM grouped\n)\nSELECT grouped.subject_id, grouped.metric, if(stats.std_metric = 0, 0, (grouped.metric - stats.avg_metric) / stats.std_metric) AS zscore\nFROM grouped\nCROSS JOIN stats\nWHERE zscore >= {threshold_sql}\nORDER BY zscore DESC\nLIMIT {limit}",
        from = base.from,
    );

    Ok(ClickHouseQuery {
        label: "outliers".to_string(),
        sql,
        params: base.params,
    })
}

pub fn lower_mentions_query(
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(table(options, "mentions"));
    add_entity_selector(&mut ctx, selector, "m", options)?;
    add_op_items(&mut ctx, items, "m", options)?;

    Ok(ClickHouseQuery {
        label: "mentions".to_string(),
        sql: ctx.finish("m.*".to_string()),
        params: ctx.params,
    })
}

pub fn lower_timeline_query(
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(table(options, "facts"));
    add_entity_selector(&mut ctx, selector, "f", options)?;
    add_op_items(&mut ctx, items, "f", options)?;

    let interval = filter_value_ident(items, "interval")?.unwrap_or_else(|| "month".to_string());
    let group_by = filter_value_path(items, "group_by")?
        .unwrap_or_else(|| Path(vec!["predicate".to_string()]));
    let bucket_expr = time_bucket_expr(&interval, "f.observed_at")?;
    let group_field = sql_field(&group_by, "f")?;

    ctx.group_by.push("bucket".to_string());
    ctx.group_by.push(group_field.clone());

    Ok(ClickHouseQuery {
        label: "timeline".to_string(),
        sql: ctx.finish(format!(
            "{bucket_expr} AS bucket, {group_field}, count() AS count"
        )),
        params: ctx.params,
    })
}

pub fn lower_fact_like_query(
    label: &str,
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(table(options, "facts"));
    add_entity_selector(&mut ctx, selector, "f", options)?;
    add_op_items(&mut ctx, items, "f", options)?;

    let group_by = filter_value_path(items, "group_by")?;
    let metric = filter_value_expr(items, "metric")?;

    let select = if let Some(group_by) = group_by {
        let group_field = sql_field(&group_by, "f")?;
        ctx.group_by.push(group_field.clone());

        if let Some(metric) = metric {
            let metric_sql = sql_expr(&metric, "f", &mut ctx)?;
            format!("{group_field}, {metric_sql} AS metric")
        } else {
            format!("{group_field}, count() AS metric")
        }
    } else {
        "f.*".to_string()
    };

    Ok(ClickHouseQuery {
        label: label.to_string(),
        sql: ctx.finish(select),
        params: ctx.params,
    })
}

pub fn lower_flows_query(
    selector: &Selector,
    items: &[OpItem],
    options: &LowerOptions,
) -> anyhow::Result<ClickHouseQuery> {
    let mut ctx = QueryParts::new(String::new());

    let depth = filter_value_number(items, "depth")?.unwrap_or(1.0) as u64;

    if depth == 0 {
        anyhow::bail!("flows depth must be >= 1");
    }

    if depth > 2 {
        anyhow::bail!("flows depth > 2 is not supported yet");
    }

    let limit = find_limit(items, options)?;

    let selected_entities =
        lower_selector_as_entity_set("selected_entities", selector, options, &mut ctx)?;

    let mut edge_filters = Vec::new();

    for item in items {
        let OpItem::Filter(filter) = item else {
            continue;
        };

        match filter.field.as_dotted().as_str() {
            "predicate" => {
                edge_filters.push(filter_to_sql_with_column(
                    filter,
                    "f.`predicate`",
                    "f",
                    &mut ctx,
                )?);
            }

            "threshold" | "limit" | "depth" | "group_by" | "metric" | "sort" | "dir" => {}

            _ => {
                edge_filters.push(filter_to_sql(filter, "f", &mut ctx)?);
            }
        }
    }

    let edge_where = if edge_filters.is_empty() {
        String::new()
    } else {
        format!("AND {}", edge_filters.join("\n    AND "))
    };

    let sql = match depth {
        1 => format!(
            "WITH\n\
             selected_entities AS (\n{selected_entities}\n\
             )\n\
             SELECT\n\
               1 AS depth,\n\
               f.`subject_id`,\n\
               f.`predicate`,\n\
               f.`object_id`,\n\
               f.`confidence`,\n\
               f.`observed_at`,\n\
               f.`source_id`,\n\
               f.`evidence_ref`\n\
             FROM {facts}\n\
             INNER JOIN selected_entities se ON f.`subject_id` = se.id\n\
             WHERE f.`object_id` IS NOT NULL\n\
               {edge_where}\n\
             ORDER BY f.`observed_at` DESC\n\
             LIMIT {limit}",
            facts = table(options, "facts"),
        ),

        2 => format!(
            "WITH\n\
             selected_entities AS (\n{selected_entities}\n\
             ),\n\
             hop1 AS (\n\
               SELECT\n\
                 1 AS depth,\n\
                 f.`subject_id`,\n\
                 f.`predicate`,\n\
                 f.`object_id`,\n\
                 f.`confidence`,\n\
                 f.`observed_at`,\n\
                 f.`source_id`,\n\
                 f.`evidence_ref`\n\
               FROM {facts}\n\
               INNER JOIN selected_entities se ON f.`subject_id` = se.id\n\
               WHERE f.`object_id` IS NOT NULL\n\
                 {edge_where}\n\
             ),\n\
             hop2 AS (\n\
               SELECT\n\
                 2 AS depth,\n\
                 f.`subject_id`,\n\
                 f.`predicate`,\n\
                 f.`object_id`,\n\
                 f.`confidence`,\n\
                 f.`observed_at`,\n\
                 f.`source_id`,\n\
                 f.`evidence_ref`\n\
               FROM {facts}\n\
               INNER JOIN hop1 h1 ON f.`subject_id` = h1.`object_id`\n\
               WHERE f.`object_id` IS NOT NULL\n\
                 {edge_where}\n\
             )\n\
             SELECT * FROM hop1\n\
             UNION ALL\n\
             SELECT * FROM hop2\n\
             ORDER BY depth ASC, observed_at DESC\n\
             LIMIT {limit}",
            facts = table(options, "facts"),
        ),

        _ => unreachable!(),
    };

    Ok(ClickHouseQuery {
        label: format!("flows_depth_{depth}"),
        sql,
        params: ctx.params,
    })
}
