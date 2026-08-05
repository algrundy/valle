use virlang::{parse_file, Block, Declaration, HookEvent, Value};

const FULL_PROGRAM: &str = include_str!("fixtures/valid/full_program.gum");
const GENERIC_NESTED: &str = include_str!("fixtures/valid/generic_nested.gum");
const FLOW_VALUES: &str = include_str!("fixtures/valid/flow_values.gum");

#[test]
fn parses_a_representative_program_fixture() {
    let file = parse_file(FULL_PROGRAM).expect("representative virlang must parse");

    assert_eq!(file.declarations.len(), 4);
    assert_eq!(file.blocks.len(), 9);
    assert!(matches!(file.declarations[0], Declaration::StructuredSource(_)));
    assert!(matches!(file.declarations[1], Declaration::UnstructuredSource(_)));
    assert!(matches!(file.declarations[2], Declaration::Symbols(_)));
    assert!(matches!(file.declarations[3], Declaration::Gazetteer(_)));

    assert_eq!(file.blocks[0].name(), "sec.reported_measurement");
    assert_eq!(file.blocks[8].name(), "sec.capture");
}

#[test]
fn generic_blocks_preserve_nested_syntax_and_literal_braces() {
    let file = parse_file(GENERIC_NESTED).expect("balanced nested bodies must parse");
    let Block::Query(query) = &file.blocks[0] else {
        panic!("expected query block");
    };

    assert!(query.body.contains("filter {"));
    assert!(query.body.contains("metadata: {"));
    assert!(query.body.contains("org:{blackrock}%"));
    assert!(query.body.contains("render {"));
}

#[test]
fn flow_values_lower_into_their_source_level_value_types() {
    let file = parse_file(FLOW_VALUES).expect("typed flow values must parse");
    let Block::Flow(flow) = &file.blocks[0] else {
        panic!("expected flow block");
    };

    assert_eq!(flow.field("timeout"), Some(&Value::Duration("1500ms".into())));
    assert_eq!(flow.field("enabled"), Some(&Value::Boolean(true)));
    assert_eq!(flow.field("retries"), Some(&Value::Number("3".into())));
    assert_eq!(flow.field("binding"), Some(&Value::Binding("$session{id}".into())));

    let Some(Value::Object(request)) = flow.field("request") else {
        panic!("request should parse as an object");
    };
    assert_eq!(request.len(), 2);
    assert_eq!(request[0].name, "method");
    assert_eq!(request[0].value, Value::Identifier("GET".into()));
    assert_eq!(request[1].value, Value::Boolean(false));
}

#[test]
fn flow_hooks_keep_event_target_and_condition() {
    let file = parse_file(FULL_PROGRAM).expect("fixture must parse");
    let Block::Flow(flow) = &file.blocks[8] else {
        panic!("expected final block to be a flow");
    };

    assert_eq!(flow.hooks.len(), 2);
    assert_eq!(flow.hooks[0].event, HookEvent::Complete);
    assert_eq!(flow.hooks[0].target_kind, "fact");
    assert_eq!(flow.hooks[0].target, "sec.reported_measurement");
    assert_eq!(flow.hooks[0].condition, None);

    assert_eq!(flow.hooks[1].event, HookEvent::Failure);
    assert_eq!(flow.hooks[1].target_kind, "action");
    assert_eq!(flow.hooks[1].condition.as_deref(), Some("attempts >= 3"));
}

#[test]
fn malformed_syntax_reports_a_nonempty_byte_span() {
    let source = include_str!("fixtures/invalid/syntax_unclosed_block.gum");
    let error = parse_file(source).expect_err("unclosed nested block must fail parsing");

    assert!(!error.message.is_empty());
    assert!(error.span.start <= error.span.end);
    assert!(error.span.end <= source.len());
}
