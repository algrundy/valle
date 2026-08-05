use virlang::compile_frontend;

struct InvalidCase {
    source: &'static str,
    expected_message: &'static str,
}

#[test]
fn semantic_validation_rejects_invalid_program_fixtures() {
    let cases = [
        InvalidCase {
            source: include_str!("fixtures/invalid/duplicate_sources.gum"),
            expected_message: "duplicate source alias `records`",
        },
        InvalidCase {
            source: include_str!("fixtures/invalid/duplicate_components.gum"),
            expected_message: "duplicate component name `demo.same`",
        },
        InvalidCase {
            source: include_str!("fixtures/invalid/gazetteer_weight.gum"),
            expected_message: "gazetteer weight must be between 0.0 and 1.0",
        },
        InvalidCase {
            source: include_str!("fixtures/invalid/empty_flow.gum"),
            expected_message: "flow component must contain at least one step",
        },
        InvalidCase {
            source: include_str!("fixtures/invalid/duplicate_steps.gum"),
            expected_message: "duplicate flow step `fetch`",
        },
    ];

    for case in cases {
        let error = compile_frontend(case.source).expect_err(case.expected_message);
        assert_eq!(error.message, case.expected_message);
        assert!(error.span.start <= error.span.end);
        assert!(error.span.end <= case.source.len());
    }
}

#[test]
fn lowering_is_deterministic_for_identical_source() {
    let source = include_str!("fixtures/valid/full_program.gum");

    let first = compile_frontend(source).expect("first compilation must succeed");
    let second = compile_frontend(source).expect("second compilation must succeed");

    assert_eq!(first, second);
}

#[test]
fn source_registry_is_canonical_even_when_declarations_are_not_sorted() {
    let source = r#"
~{zeta}[https://example.com]
#{alpha}[data.csv]
@{middle}[symbols.gum]
flow demo.capture { step fetch { action: goto } }
"#;

    let program = compile_frontend(source).expect("program must lower");
    let aliases = program.sources.keys().map(String::as_str).collect::<Vec<_>>();

    assert_eq!(aliases, vec!["alpha", "middle", "zeta"]);
}
