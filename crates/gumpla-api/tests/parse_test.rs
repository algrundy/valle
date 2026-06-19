#[cfg(test)]
mod parse_test {
    use gumpla_api::gumption::{parse_gumption_script, plan_gumption, validate_gumption};

    use gumpla_api::gumption::ast::{Expr, OperationBlock, Operator, SortDir};

    #[test]
    fn parses_full_pca_provider_script() {
        let input = include_str!("example.gumption");

        let script = parse_gumption_script(input).expect("example.gumption should parse");

        validate_gumption(&script).expect("example.gumption should validate");

        let plan = plan_gumption(&script).expect("example.gumption should plan");

        assert_eq!(plan.script.queries.len(), 7);
        assert!(plan.script.render.is_some());

        let first = &plan.script.queries[0];

        assert_eq!(first.selector.target.as_str(), "entities");
        assert_eq!(first.selector.filters.len(), 5);

        match &first.operation {
            OperationBlock::Profile(op) => {
                assert_eq!(op.items.len(), 4);
            }
            other => panic!("expected profile operation, got {other:?}"),
        }
    }

    #[test]
    fn parses_facts_query_with_in_time_metric_and_sort() {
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

        let script = parse_gumption_script(input).expect("facts query should parse");

        validate_gumption(&script).expect("facts query should validate");

        assert_eq!(script.queries.len(), 1);

        let query = &script.queries[0];

        println!("{:?}", query.operation);

        match &query.operation {
            OperationBlock::Facts(op) => {
                assert_eq!(op.items.len(), 7);

                let has_predicate_in = op.items.iter().any(|item| {
                    let gumpla_api::gumption::ast::OpItem::Filter(filter) = item else {
                        return false;
                    };

                    filter.field.as_dotted() == "predicate"
                        && filter.op == Operator::In
                        && matches!(filter.value, Expr::List(_))
                });

                assert!(has_predicate_in);

                let has_sort_desc = op.items.iter().any(|item| {
                    let gumpla_api::gumption::ast::OpItem::Sort(sort) = item else {
                        return false;
                    };

                    sort.field.as_dotted() == "metric" && sort.dir == SortDir::Desc
                });

                assert!(has_sort_desc);
            }

            other => panic!("expected facts operation, got {other:?}"),
        }
    }

    #[test]
    fn rejects_in_without_list() {
        let input = r#"
        from entities {
            topic in pca_provider
        }
        -> facts {
            limit = 10
        }
    "#;

        let script = parse_gumption_script(input).expect("syntax should parse");

        let err =
            validate_gumption(&script).expect_err("validator should reject `in` without list");

        assert!(err.to_string().contains("in"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_backwards_time_range() {
        let input = r#"
        from entities {
            entity_type = organization
        }
        -> timeline {
            time observed_at between 2024-12-31 and 2019-01-01
        }
    "#;

        let script = parse_gumption_script(input).expect("syntax should parse");

        let err =
            validate_gumption(&script).expect_err("validator should reject backwards time range");

        assert!(
            err.to_string().contains("starts after"),
            "unexpected error: {err}"
        );
    }
}
