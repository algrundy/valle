use gumlang::{parse_file, Block, Declaration, HookEvent, Value};

#[test]
fn parses_sources_and_typed_flow() {
    let source = r#"
#{board}[data/board.tsv]
~{frtib}[https://www.frtib.gov/about-us/board-members/]
+[./gazetteers/legislators.txt, 0.9]

flow tsp.frtib_board_capture {
    source: frtib_gov
    kind: web_capture
    url: "https://www.frtib.gov/about-us/board-members/"
    timeout: 20000ms
    settle: 500ms

    step open_page {
        action: goto
        wait: networkidle
        capture: board_members_page
    }

    step capture_bios {
        action: open_results
        selector: ".board-member-link"
        indexes: [1, 2, 3, 4, 5]
        wait: domcontentloaded
        capture: board_bio
    }

    on complete -> fact tsp.board_member
    on failure -> action tsp.notify_failure
}
"#;

    let file = parse_file(source).expect("valid gumlang");
    assert_eq!(file.declarations.len(), 3);
    assert!(matches!(file.declarations[0], Declaration::StructuredSource(_)));

    let Block::Flow(flow) = &file.blocks[0] else { panic!("expected flow") };
    assert_eq!(flow.name, "tsp.frtib_board_capture");
    assert_eq!(flow.steps.len(), 2);
    assert_eq!(flow.steps[1].name, "capture_bios");
    assert_eq!(flow.hooks.len(), 2);
    assert_eq!(flow.hooks[0].event, HookEvent::Complete);
    assert_eq!(flow.hooks[0].target, "tsp.board_member");

    assert_eq!(flow.field("kind"), Some(&Value::Identifier("web_capture".into())));
    assert_eq!(flow.steps[1].field("indexes"), Some(&Value::Array(vec![
        Value::Number("1".into()),
        Value::Number("2".into()),
        Value::Number("3".into()),
        Value::Number("4".into()),
        Value::Number("5".into()),
    ])));
}

#[test]
fn recognizes_all_v2_block_types() {
    let source = r#"
fact x.a { predicate: reported }
query x.b { use x.a filter { subject.id like "org:blackrock%" } }
search x.c { index: documents }
compare x.d { left: query x.b right: search x.c }
view x.e { use x.b refresh: manual }
action x.f { run: "./thing" }
gumline x.g { flow x.h | fact x.a }
symbols { FILED = "filed" }
flow x.h { source: site kind: web_capture url: "https://example.com" }
"#;

    let file = parse_file(source).expect("valid blocks");
    assert_eq!(file.blocks.len(), 9);
    assert!(matches!(file.blocks[0], Block::Fact(_)));
    assert!(matches!(file.blocks[8], Block::Flow(_)));
}

#[test]
fn retains_nested_generic_block_body() {
    let source = r#"
query tsp.blackrock_contracts {
    use tsp.contract_awards
    filter {
        subject.id like "org:blackrock%"
        value_number >= 1000000000
    }
    render { view: timeline }
}
"#;

    let file = parse_file(source).expect("generic query should parse");
    let Block::Query(query) = &file.blocks[0] else { panic!("expected query") };
    assert!(query.body.contains("filter"));
    assert!(query.body.contains("render"));
    assert!(query.body.contains("org:blackrock%"));
}

#[test]
fn reports_a_span_for_invalid_input() {
    let error = parse_file("flow broken { timeout: }").expect_err("invalid flow");
    assert!(error.span.start <= error.span.end);
    assert!(!error.message.is_empty());
}
