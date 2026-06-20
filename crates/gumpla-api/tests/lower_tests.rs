#[cfg(test)]
mod lower_test {
    use gumpla_api::gumption::{lower_gumption_to_clickhouse, parse_gumption_script};

    #[test]
    fn lowers_facts_query_to_parameterized_clickhouse_sql() {
        let input = r#"
        from entities {
            entity_type = organization
            topic = pca_provider
            jurisdiction = MN
        }
        -> facts {
            predicate in [billed_medicaid, registered_as]
            value_number >= 100000
            time observed_at between 2019-01-01 and 2024-12-31
            group_by = subject_id
            metric = sum(value_number)
            sort = metric desc
            limit = 50
        }
        "#;

        let script = parse_gumption_script(input).expect("script should parse");
        let lowered = lower_gumption_to_clickhouse(&script).expect("script should lower");

        assert_eq!(lowered.queries.len(), 1);

        let query = &lowered.queries[0];
        let sql = &query.sql;

        assert!(sql.contains("FROM `gumpla`.`facts` AS f"), "{sql}");
        assert!(sql.contains("f.subject_type = {p0:String}"), "{sql}");
        assert!(sql.contains("etm.topic_id = {p1:String}"), "{sql}");

        assert!(
            sql.contains("JSONExtractString(f.properties_json, 'jurisdiction') = {p2:String}"),
            "{sql}"
        );

        assert!(
            sql.contains("f.`predicate` IN ({p3:String}, {p4:String})"),
            "{sql}"
        );

        assert!(sql.contains("f.`value_number` >= {p5:Float64}"), "{sql}");

        assert!(
            sql.contains(
                "f.`observed_at` BETWEEN parseDateTime64BestEffort({p6:String}) AND parseDateTime64BestEffort({p7:String})"
            ),
            "{sql}"
        );

        assert!(sql.contains("sum(f.`value_number`) AS metric"), "{sql}");
        assert!(sql.contains("GROUP BY f.`subject_id`"), "{sql}");
        assert!(sql.contains("ORDER BY metric DESC"), "{sql}");
        assert!(sql.contains("LIMIT 50"), "{sql}");

        assert_eq!(query.params.len(), 8);

        let params = format!("{:?}", query.params);

        assert!(params.contains("organization"), "{params}");
        assert!(params.contains("pca_provider"), "{params}");
        assert!(params.contains("MN"), "{params}");
        assert!(params.contains("billed_medicaid"), "{params}");
        assert!(params.contains("registered_as"), "{params}");
        assert!(params.contains("100000"), "{params}");
        assert!(params.contains("2019-01-01"), "{params}");
        assert!(params.contains("2024-12-31"), "{params}");
    }

    #[test]
    fn lowers_mentions_regex_to_parameterized_match() {
        let input = r#"
        from entities {
            entity_type = organization
            topic = pca_provider
        }
        -> mentions {
            source in [mn_legislative_auditor, cms_audit]
            surface_text # "(?i)personal care assistant"
            sort = observed_at desc
            limit = 25
        }
        "#;

        let script = parse_gumption_script(input).expect("script should parse");
        let lowered = lower_gumption_to_clickhouse(&script).expect("script should lower");

        assert_eq!(lowered.queries.len(), 1);

        let query = &lowered.queries[0];
        let sql = &query.sql;

        assert!(sql.contains("FROM `gumpla`.`mentions` AS m"), "{sql}");
        assert!(sql.contains("m.entity_type = {p0:String}"), "{sql}");
        assert!(sql.contains("etm.topic_id = {p1:String}"), "{sql}");

        assert!(
            sql.contains("m.`source` IN ({p2:String}, {p3:String})"),
            "{sql}"
        );

        assert!(
            sql.contains("match(toString(m.`surface_text`), {p4:String})"),
            "{sql}"
        );

        assert!(sql.contains("ORDER BY m.`observed_at` DESC"), "{sql}");
        assert!(sql.contains("LIMIT 25"), "{sql}");

        assert_eq!(query.params.len(), 5);

        let params = format!("{:?}", query.params);

        assert!(params.contains("organization"), "{params}");
        assert!(params.contains("pca_provider"), "{params}");
        assert!(params.contains("mn_legislative_auditor"), "{params}");
        assert!(params.contains("cms_audit"), "{params}");
        assert!(params.contains("(?i)personal care assistant"), "{params}");
    }

    #[test]
    fn lowers_flows_depth_two_as_two_hop_query() {
        let input = r#"
        from entities {
            entity_type = organization
            topic = pca_provider
            jurisdiction = MN
        }
        -> flows {
            predicate in [
                owned_by,
                registered_agent_of,
                shares_address_with
            ]

            depth = 2
            limit = 50
        }
        "#;

        let script = parse_gumption_script(input).expect("script should parse");
        let lowered = lower_gumption_to_clickhouse(&script).expect("script should lower");

        assert_eq!(lowered.queries.len(), 1);

        let query = &lowered.queries[0];
        let sql = &query.sql;

        assert!(sql.contains("selected_entities AS"), "{sql}");
        assert!(sql.contains("hop1 AS"), "{sql}");
        assert!(sql.contains("hop2 AS"), "{sql}");

        assert!(sql.contains("1 AS depth"), "{sql}");
        assert!(sql.contains("2 AS depth"), "{sql}");

        assert!(
            sql.contains("INNER JOIN selected_entities se ON f.`subject_id` = se.id"),
            "{sql}"
        );
        assert!(
            sql.contains("INNER JOIN hop1 h1 ON f.`subject_id` = h1.`object_id`"),
            "{sql}"
        );

        assert!(
            sql.contains("f.`predicate` IN ({p3:String}, {p4:String}, {p5:String})"),
            "{sql}"
        );

        assert!(sql.contains("UNION ALL"), "{sql}");
        assert!(sql.contains("ORDER BY depth ASC"), "{sql}");
        assert!(sql.contains("LIMIT 50"), "{sql}");

        let params = format!("{:?}", query.params);

        assert!(params.contains("organization"), "{params}");
        assert!(params.contains("pca_provider"), "{params}");
        assert!(params.contains("MN"), "{params}");
        assert!(params.contains("owned_by"), "{params}");
        assert!(params.contains("registered_agent_of"), "{params}");
        assert!(params.contains("shares_address_with"), "{params}");
    }
}
