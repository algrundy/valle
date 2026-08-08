use extractlib::{
    ComponentRef, ExtractionContext, ExtractionEvent, ExtractionPlan, InMemoryArtifact,
    VecEventSink, default_component_registry, execute_decoder,
};

#[test]
fn html_decoder_preserves_artifact_provenance() {
    let registry = default_component_registry().expect("registry");
    let mut artifact = InMemoryArtifact::new(
        "artifact:test",
        "source:test",
        Some("https://example.test/filing".into()),
        Some("text/html".into()),
        b"<html><head><title>Filing</title></head><body><h1>Revenue</h1><p>$10</p></body></html>"
            .to_vec(),
    );
    let plan = ExtractionPlan {
        plan_id: "plan:test".into(),
        decoder: ComponentRef {
            id: "document.html.visible_text".into(),
            revision: 1,
        },
        analyzers: vec![],
    };
    let context = ExtractionContext {
        execution_id: "execution:test".into(),
        tenant_scope: Some("tenant:test".into()),
        deadline_unix_ms: None,
    };
    let mut sink = VecEventSink::default();

    let report = execute_decoder(&registry, &plan, &context, &mut artifact, &mut sink)
        .expect("decode succeeds");

    assert!(report.complete);
    assert_eq!(sink.events.len(), 3);
    let block = sink
        .events
        .iter()
        .find_map(|event| match event {
            ExtractionEvent::Block { block } => Some(block),
            _ => None,
        })
        .expect("block emitted");
    assert_eq!(block.evidence.artifact_id, "artifact:test");
    assert_eq!(block.evidence.dom_path.as_deref(), Some("html > body"));
    assert!(block.text.as_deref().unwrap().contains("Revenue $10"));
}

#[test]
fn plans_pin_component_revisions() {
    let registry = default_component_registry().expect("registry");
    let mut artifact = InMemoryArtifact::new(
        "artifact:test",
        "source:test",
        None,
        Some("text/html".into()),
        b"<html><body>hello</body></html>".to_vec(),
    );
    let plan = ExtractionPlan {
        plan_id: "plan:test".into(),
        decoder: ComponentRef {
            id: "document.html.visible_text".into(),
            revision: 999,
        },
        analyzers: vec![],
    };
    let context = ExtractionContext {
        execution_id: "execution:test".into(),
        tenant_scope: None,
        deadline_unix_ms: None,
    };

    let error = execute_decoder(
        &registry,
        &plan,
        &context,
        &mut artifact,
        &mut VecEventSink::default(),
    )
    .expect_err("revision mismatch must fail");

    assert!(error.to_string().contains("revision mismatch"));
}
