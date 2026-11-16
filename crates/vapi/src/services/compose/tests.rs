use std::collections::BTreeMap;

use prost_types::{ListValue, Struct, Value, value::Kind};
use tonic::Request;

use super::{
    ComposerApi,
    lower::{lower, lower_with_components},
    manifest::{resolve, resolve_with_components},
    store::{CompositionStore, MemoryCompositionStore},
    submission_tests::saved_request,
};
use crate::{
    AppState,
    proto::{
        Composition, Link, PlanCompositionRequest, Symbol, SymbolKind,
        composer_service_server::ComposerService,
    },
};

pub(super) fn text(text: &str) -> Value {
    Value {
        kind: Some(Kind::StringValue(text.into())),
    }
}

fn text_list(items: &[&str]) -> Value {
    Value {
        kind: Some(Kind::ListValue(ListValue {
            values: items.iter().map(|item| text(item)).collect(),
        })),
    }
}

pub(super) fn settings(fields: &[(&str, Value)]) -> Struct {
    Struct {
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).into(), value.clone()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn symbol(id: &str, label: &str, catalog_ref: &str, kind: SymbolKind) -> Symbol {
    Symbol {
        id: id.into(),
        kind: kind as i32,
        label: label.into(),
        catalog_ref: catalog_ref.into(),
        annotation: String::new(),
        source_url: None,
        settings: None,
    }
}

pub(super) fn complete_composition() -> Composition {
    let mut source = symbol(
        "sym_a",
        "SEC filings",
        "catalog/sec-edgar-target",
        SymbolKind::Target,
    );

    source.settings = Some(settings(&[("forms", text_list(&["10-K"]))]));

    let extractor = symbol(
        "sym_b",
        "Extract 10-K",
        "catalog/filing-extractor",
        SymbolKind::Extractor,
    );

    Composition {
        composition_version: 1,
        space_id: "sec-research".into(),
        composition_id: "ten-k".into(),
        title: "10-K intelligence".into(),
        symbols: vec![source, extractor],
        links: vec![Link {
            id: "link_1".into(),
            from_symbol_id: "sym_a".into(),
            to_symbol_id: "sym_b".into(),
            from_port: "documents".into(),
            to_port: "documents".into(),
        }],
        settings: None,
    }
}

fn diagnostic_codes(plan: &crate::proto::CompositionPlan) -> Vec<&str> {
    plan.diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

#[test]
fn a_complete_composition_is_deployable() {
    let plan = resolve(&complete_composition());

    assert!(plan.deployable, "{:#?}", plan.diagnostics);
    assert!(plan.diagnostics.is_empty());
    assert_eq!(plan.paths.len(), 1);
    assert!(!plan.composition_digest.is_empty());

    let summary = plan.summary.expect("plan has a summary");
    assert_eq!(summary.symbol_count, 2);
    assert_eq!(summary.parallel_path_count, 1);
}

#[test]
fn a_feedback_composition_lowers_and_plans_but_cannot_deploy_yet() {
    let composition = Composition {
        composition_version: 1,
        space_id: "feedback-test".into(),
        composition_id: "feedback-test".into(),
        title: "Feedback test".into(),
        symbols: vec![
            symbol("a", "First relay", "catalog/relay", SymbolKind::Service),
            symbol("b", "Second relay", "catalog/relay", SymbolKind::Service),
        ],
        links: vec![
            Link {
                id: "forward".into(),
                from_symbol_id: "a".into(),
                to_symbol_id: "b".into(),
                from_port: "out".into(),
                to_port: "in".into(),
            },
            Link {
                id: "return".into(),
                from_symbol_id: "b".into(),
                to_symbol_id: "a".into(),
                from_port: "out".into(),
                to_port: "in".into(),
            },
        ],
        settings: None,
    };

    let lowering = lower(&composition).expect("feedback links lower to Valang");
    // Both directions become declared routes on the port's real contract.
    assert!(lowering.source.contains("from: first-relay, to: second-relay, contract: relay.signal"));
    assert!(lowering.source.contains("from: second-relay, to: first-relay, contract: relay.signal"));

    let plan = resolve(&composition);
    assert!(!plan.deployable);
    assert!(diagnostic_codes(&plan).contains(&"feedback_routing_unavailable"));
    assert_eq!(
        plan.paths.len(),
        1,
        "the layout skeleton has one finite path"
    );
    assert_eq!(plan.paths[0].symbol_ids, vec!["a", "b"]);
}

#[test]
fn missing_vgate_releases_make_an_otherwise_valid_plan_undeployable() {
    let composition = complete_composition();
    let plan = resolve_with_components(&composition, &Default::default());

    assert!(!plan.deployable);
    assert_eq!(
        plan.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "catalog_item_unavailable")
            .count(),
        composition.symbols.len()
    );
}

#[test]
fn missing_forms_prevents_deployment() {
    let mut composition = complete_composition();
    composition.symbols[0].settings = None;

    let plan = resolve(&composition);

    assert!(!plan.deployable);
    assert!(
        diagnostic_codes(&plan).contains(&"missing_setting"),
        "{:#?}",
        plan.diagnostics
    );

    let diagnostic = plan
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "missing_setting")
        .expect("missing-setting diagnostic");

    let anchor = diagnostic.anchor.as_ref().expect("diagnostic is anchored");
    assert_eq!(anchor.symbol_id_for_setting, "sym_a");
}

#[test]
fn lowering_the_same_composition_is_deterministic() {
    let composition = complete_composition();

    let first = lower(&composition).expect("first lowering succeeds");
    let second = lower(&composition).expect("second lowering succeeds");

    assert_eq!(first.source, second.source);
    assert_eq!(first.digest, second.digest);
}

#[test]
fn lowering_uses_the_current_version_from_component_release() {
    let composition = complete_composition();
    let mut components = crate::catalog::test_component_map();
    let Some(crate::catalog::CatalogRelease::Component(release)) =
        components.get_mut("virgil:sec-edgar-target")
    else {
        unreachable!("fixture is a component release");
    };
    release.version = "2.7.9".into();
    release.descriptor.version =
        valle_core::components::ComponentVersion::declared("2.7.9").unwrap();

    let lowering = lower_with_components(&composition, &components).unwrap();

    assert!(
        lowering
            .source
            .contains("uses: virgil:sec-edgar-target@2.7.9")
    );
}

#[test]
fn symbol_order_does_not_change_lowering() {
    let composition = complete_composition();
    let mut reordered = composition.clone();
    reordered.symbols.reverse();

    let original = lower(&composition).expect("original lowers");
    let reordered = lower(&reordered).expect("reordered composition lowers");

    assert_eq!(original.source, reordered.source);
    assert_eq!(original.digest, reordered.digest);
}

#[test]
fn resolve_compiles_the_lowered_valang() {
    let composition = complete_composition();
    let lowering = lower(&composition).expect("composition lowers");

    valang::compile(&lowering.source, crate::catalog::compile_options())
        .unwrap_or_else(|error| panic!("{error}\n\n{}", lowering.source));

    let plan = resolve(&composition);
    assert!(plan.deployable, "{:#?}", plan.diagnostics);
}

#[test]
fn resident_catalog_items_lower_to_the_service_lane() {
    let composition = Composition {
        composition_version: 1,
        space_id: "service-test".into(),
        composition_id: "service-test".into(),
        title: "Service test".into(),
        symbols: vec![symbol(
            "service",
            "Fact store",
            "catalog/fact-store",
            SymbolKind::Service,
        )],
        links: vec![],
        settings: None,
    };
    let lowering = lower(&composition).expect("service lowers");
    let manifest = valang::compile(&lowering.source, crate::catalog::compile_options())
        .expect("lowered service compiles");

    assert_eq!(
        manifest.systems[0].runtime_lane,
        valang::RuntimeLane::Service
    );
}

#[tokio::test]
async fn public_api_plans_commits_and_replays_a_composition() {
    let inbox = std::sync::Arc::new(super::submission_tests::TestInbox::default());
    let store: std::sync::Arc<dyn CompositionStore> =
        std::sync::Arc::new(MemoryCompositionStore::default());
    let api = ComposerApi::new(AppState::default())
        .with_store(store.clone())
        .with_inbox(inbox.clone());
    let composition = complete_composition();

    // Vux first asks Composer what the drawing would become.
    let plan = api
        .plan_composition(Request::new(PlanCompositionRequest {
            composition: Some(composition.clone()),
        }))
        .await
        .expect("planning request succeeds")
        .into_inner();

    assert!(plan.deployable, "{:#?}", plan.diagnostics);

    // Vux saves, then commits that revision with the digest it previewed.
    let mut request = saved_request(&api, composition.clone()).await;
    request.request_key = "test-deploy-1".into();
    assert_eq!(request.expected_composition_digest, plan.composition_digest);

    let receipt = api
        .commit_composition(Request::new(request.clone()))
        .await
        .expect("commit request succeeds")
        .into_inner();

    assert!(receipt.accepted);
    assert!(!receipt.replayed);
    assert!(receipt.deployment_id.is_empty());
    assert!(receipt.execution_id.is_empty());
    assert!(!receipt.submission_id.is_empty());
    assert_eq!(receipt.submission_status, "pending");
    let rows = inbox.rows.lock().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, lower(&composition).unwrap().source);
    assert_eq!(rows[0].source_digest, plan.composition_digest);
    assert_eq!(rows[0].author_plane, "system");
    assert_eq!(rows[0].profile, "valle");
    drop(rows);

    let committed_plan = receipt.plan.as_ref().expect("receipt contains plan");
    assert_eq!(committed_plan.composition_digest, plan.composition_digest);
    let source = receipt.source.as_ref().expect("receipt names its revision");
    assert_eq!(
        (source.composition_id.as_str(), source.revision),
        ("ten-k", 1)
    );
    assert_eq!(source.composition_digest, plan.composition_digest);

    // A repeated button press with the same key returns the first result.
    // A new API instance has no local receipt cache: durable inbox replay.
    let replay = ComposerApi::new(AppState::default())
        .with_store(store)
        .with_inbox(inbox)
        .commit_composition(Request::new(request))
        .await
        .expect("replayed request succeeds")
        .into_inner();

    assert!(replay.accepted);
    assert!(replay.replayed);
    assert_eq!(replay.submission_id, receipt.submission_id);
    assert_eq!(replay.deployment_id, receipt.deployment_id);
    assert_eq!(replay.execution_id, receipt.execution_id);
}

#[tokio::test]
async fn public_api_rejects_a_digest_that_was_not_previewed() {
    let api = ComposerApi::new(AppState::default());
    let mut request = saved_request(&api, complete_composition()).await;
    request.request_key = "wrong-digest".into();
    request.expected_composition_digest = "not-the-previewed-digest".into();

    let receipt = api
        .commit_composition(Request::new(request))
        .await
        .expect("commit request returns a receipt")
        .into_inner();

    assert!(!receipt.accepted);

    let plan = receipt.plan.expect("rejected receipt contains plan");
    assert!(
        diagnostic_codes(&plan).contains(&"digest_mismatch"),
        "{:#?}",
        plan.diagnostics
    );
}

#[test]
fn a_symbol_nothing_feeds_takes_its_inputs_from_scheduled_work() {
    let composition = Composition {
        composition_version: 1,
        space_id: "sec-research".into(),
        composition_id: "lone-extractor".into(),
        title: "Extract uploaded filings".into(),
        symbols: vec![symbol(
            "sym_b",
            "Extract 10-K",
            "catalog/filing-extractor",
            SymbolKind::Extractor,
        )],
        links: vec![],
        settings: None,
    };
    let plan = resolve(&composition);
    assert!(plan.deployable, "{:#?}", plan.diagnostics);
    assert_eq!(diagnostic_codes(&plan), ["scheduled_input"]);
    assert_eq!(
        plan.diagnostics[0].severity,
        crate::proto::Severity::Info as i32
    );
    let source = lower(&composition).unwrap().source;
    assert!(source.contains("reads: [filing.documents]"), "{source}");
}

#[test]
fn a_partly_fed_symbol_still_needs_every_required_input_connected() {
    let mut composition = complete_composition();
    composition.symbols.push(symbol(
        "sym_c",
        "Review",
        "catalog/filing-review",
        SymbolKind::Extractor,
    ));
    composition.links.push(Link {
        id: "link_2".into(),
        from_symbol_id: "sym_b".into(),
        to_symbol_id: "sym_c".into(),
        from_port: "records".into(),
        to_port: "records".into(),
    });
    let plan = resolve(&composition);
    assert!(!plan.deployable);
    assert!(
        diagnostic_codes(&plan).contains(&"unfed_input"),
        "{:#?}",
        plan.diagnostics
    );
    assert!(!diagnostic_codes(&plan).contains(&"scheduled_input"));
}
