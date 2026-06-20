#[cfg(test)]
mod lower_test {
    use gumpla_api::gumption::{lower_gumption_to_clickhouse, parse_gumption_script};

    #[test]
    fn lowers_facts_query_to_clickhouse_sql() {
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
        let sql = &lowered.queries[0].sql;

        assert!(sql.contains("FROM `gumpla`.`facts` AS f"), "{sql}");
        assert!(sql.contains("f.subject_type = 'organization'"), "{sql}");
        assert!(sql.contains("etm.topic_id = 'pca_provider'"), "{sql}");
        assert!(
            sql.contains("f.`predicate` IN ('billed_medicaid', 'registered_as')"),
            "{sql}"
        );
        assert!(sql.contains("f.`value_number` >= 100000"), "{sql}");
        assert!(sql.contains("sum(f.`value_number`) AS metric"), "{sql}");
        assert!(sql.contains("GROUP BY f.`subject_id`"), "{sql}");
        assert!(sql.contains("ORDER BY metric DESC"), "{sql}");
        assert!(sql.contains("LIMIT 50"), "{sql}");
    }

    #[test]
    fn lowers_mentions_regex_to_match() {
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
        let sql = &lowered.queries[0].sql;

        assert!(sql.contains("FROM `gumpla`.`mentions` AS m"), "{sql}");
        assert!(sql.contains("m.entity_type = 'organization'"), "{sql}");
        assert!(
            sql.contains("m.`source` IN ('mn_legislative_auditor', 'cms_audit')"),
            "{sql}"
        );
        assert!(
            sql.contains("match(toString(m.`surface_text`), '(?i)personal care assistant')"),
            "{sql}"
        );
        assert!(sql.contains("ORDER BY m.`observed_at` DESC"), "{sql}");
        assert!(sql.contains("LIMIT 25"), "{sql}");
    }
}
