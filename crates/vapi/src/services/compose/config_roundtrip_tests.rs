//! Configuration a person sets in the builder must reach the service exactly.
//!
//! Each case follows a value the whole way: protobuf settings → validation →
//! Valang lowering → Valang compilation → Valled runner plans and the mounted
//! `service.json` / Wasm binding configuration. Values that cannot make that
//! trip are refused with a diagnostic naming where they are, never dropped.

use std::{collections::BTreeMap, sync::Arc};

use prost_types::{ListValue, Struct, Value, value::Kind};
use serde_json::json;

use super::{
    lower::lower_with_components,
    manifest::{resolve, test_schemas},
};
use crate::{
    catalog,
    proto::{Composition, Link, Symbol, SymbolKind},
};

fn to_prost(value: &serde_json::Value) -> Value {
    catalog::json_to_prost_value(value)
}

fn to_struct(value: serde_json::Value) -> Struct {
    match to_prost(&value).kind {
        Some(Kind::StructValue(fields)) => fields,
        _ => panic!("settings must be an object"),
    }
}

fn from_prost(value: &Value) -> serde_json::Value {
    match &value.kind {
        Some(Kind::StructValue(fields)) => serde_json::Value::Object(
            fields
                .fields
                .iter()
                .map(|(key, value)| (key.clone(), from_prost(value)))
                .collect(),
        ),
        Some(Kind::ListValue(list)) => list.values.iter().map(from_prost).collect(),
        Some(Kind::NumberValue(number)) if number.fract() == 0.0 => json!(*number as i64),
        Some(Kind::NumberValue(number)) => json!(number),
        Some(Kind::StringValue(text)) => json!(text),
        Some(Kind::BoolValue(flag)) => json!(flag),
        _ => serde_json::Value::Null,
    }
}

fn symbol(id: &str, label: &str, catalog_ref: &str, kind: SymbolKind, settings: Struct) -> Symbol {
    Symbol {
        id: id.into(),
        kind: kind as i32,
        label: label.into(),
        catalog_ref: catalog_ref.into(),
        settings: Some(settings),
        annotation: String::new(),
        source_url: None,
    }
}

fn composition(symbols: Vec<Symbol>, links: Vec<Link>) -> Composition {
    Composition {
        composition_version: 1,
        space_id: "valle:public".into(),
        composition_id: "rf-capture".into(),
        title: "RF capture".into(),
        symbols,
        links,
        settings: Some(to_struct(json!({"scope": "public"}))),
    }
}

/// Receiver settings with every shape the old lowering dropped or renamed.
fn receiver_settings() -> serde_json::Value {
    json!({
        "bindings": {
            "lab_1": {
                "backend": "fixture",
                "space_id": "valle:public",
                "minimum_hz": 88000000.5,
                "sample_rates_hz": [2048000, 250000],
                "gains_db": {"lna": 16.5, "vga": 20},
                "flags": [],
                "note": "",
                "quoted": "say \"hi\"\n\tback\\slash",
                "nested": {"enabled": true, "steps": [1, 2.25, {"deep": false}], "empty": {}}
            }
        }
    })
}

fn plans_for(composition: &Composition) -> (valang::ValangManifest, Vec<valled::proto::deploy::DeploymentPlan>) {
    let components = catalog::test_component_map();
    let lowering = lower_with_components(composition, &components).expect("lowers");
    let manifest = valang::compile(&lowering.source, catalog::compile_options())
        .unwrap_or_else(|error| panic!("{error}\n{}", lowering.source));
    let config = valled::proto::deploy::DeploymentConfig {
        worker_image: "valle/vworker:test".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: String::new(),
        minio_region: String::new(),
        minio_access_key: String::new(),
        minio_secret_key: String::new(),
        minio_allow_http: false,
    };
    let deployments =
        valled::deploy::planner::compile(&lowering.digest, &manifest, &config).expect("plans");
    (manifest, deployments)
}

#[test]
fn nested_numeric_and_decimal_service_settings_reach_service_json_unchanged() {
    let composition = composition(
        vec![symbol(
            "rx",
            "RF receiver",
            "catalog/receiver",
            SymbolKind::Service,
            to_struct(receiver_settings()),
        )],
        vec![],
    );

    let plan = resolve(&composition);
    assert!(plan.deployable, "{:#?}", plan.diagnostics);

    let (manifest, mut deployments) = plans_for(&composition);
    valled::deploy::planner::attach_native_services(
        &manifest,
        &mut deployments,
        &[catalog::test_native_receiver()],
    )
    .unwrap();
    let native = deployments[0]
        .runners
        .iter()
        .find_map(|runner| runner.service.as_ref()?.native.as_ref())
        .expect("the receiver is a native service runner");

    // Exactly what the person set, key for key and number for number.
    assert_eq!(native.configuration["bindings"], receiver_settings()["bindings"]);
    // And the Valled-owned envelope is still Valled's.
    assert_eq!(native.configuration["schema_version"], json!(1));
    // The world carries the composition's declared visibility.
    assert_eq!(manifest.worlds[0].scope, valang::Scope::Public);
}

#[tokio::test]
async fn valled_accepts_the_same_configuration_vapi_validated() {
    let composition = composition(
        vec![symbol(
            "rx",
            "RF receiver",
            "catalog/receiver",
            SymbolKind::Service,
            to_struct(receiver_settings()),
        )],
        vec![],
    );
    let lowering = lower_with_components(&composition, &catalog::test_component_map()).unwrap();
    let manifest = valang::compile(&lowering.source, catalog::compile_options()).unwrap();
    let descriptor = catalog::test_native_receiver();
    let schemas = valled::deploy::schemas::MemorySchemas::default()
        .with(&descriptor.configuration_schema, catalog::test_receiver_schema());
    let deployments = valled::deploy::actuate::Deployer::with_store(
        valled::proto::deploy::DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: String::new(),
            minio_region: String::new(),
            minio_access_key: String::new(),
            minio_secret_key: String::new(),
            minio_allow_http: false,
        },
        Arc::new(object_store::memory::InMemory::new()),
    )
    .with_native_services(vec![descriptor])
    .with_schema_source(Arc::new(schemas))
    .deploy(&lowering.digest, &manifest)
    .await
    .expect("Valled's authoritative gate accepts it");
    assert_eq!(deployments.len(), 1);
}

#[test]
fn snake_case_keys_and_decimals_reach_the_wasm_binding() {
    let composition = composition(
        vec![symbol(
            "analyze",
            "Analyze",
            "catalog/rf-analyze",
            SymbolKind::Extractor,
            to_struct(json!({"fft_size": 4096, "minimum_snr_db": 12.5})),
        )],
        vec![],
    );
    let plan = resolve(&composition);
    assert!(plan.deployable, "{:#?}", plan.diagnostics);

    let (_, deployments) = plans_for(&composition);
    let binding = deployments[0]
        .runners
        .iter()
        .flat_map(|runner| runner.plan.bindings.iter())
        .next()
        .expect("one Wasm binding");
    // The component reads exactly these keys (rf-analyze rejects unknown ones).
    assert_eq!(
        binding.configuration,
        BTreeMap::from([
            ("fft_size".to_owned(), "4096".to_owned()),
            ("minimum_snr_db".to_owned(), "12.5".to_owned()),
        ])
    );
}

#[test]
fn unsupported_values_fail_with_a_path_instead_of_disappearing() {
    let cases = [
        (json!({"bindings": {"lab": {"backend": "fixture", "sample_rates_hz": [2048000], "gains_db": {}, "serial": null}}}), "/bindings/lab/serial"),
        (json!({"bindings": {"lab": {"backend": "fixture", "sample_rates_hz": [9007199254740993.0_f64], "gains_db": {}}}}), "/bindings/lab/sample_rates_hz/0"),
        (json!({"bindings": {"lab": {"backend": "fixture", "sample_rates_hz": [2048000], "gains_db": {"bad key": 1}}}}), "/bindings/lab/gains_db/bad key"),
    ];
    for (settings, path) in cases {
        let composition = composition(
            vec![symbol("rx", "RF receiver", "catalog/receiver", SymbolKind::Service, to_struct(settings))],
            vec![],
        );
        let plan = resolve(&composition);
        assert!(!plan.deployable);
        let diagnostic = plan
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "unsupported_setting_value")
            .unwrap_or_else(|| panic!("{path}: {:#?}", plan.diagnostics));
        assert!(diagnostic.message.contains(path), "{}", diagnostic.message);
        let Err(error) = lower_with_components(&composition, &catalog::test_component_map())
        else {
            panic!("lowering must refuse {path} rather than skip it");
        };
        assert_eq!(error.code, "unsupported_setting_value");
    }

    // A non-finite number cannot be expressed in JSON at all; build it directly.
    let mut settings = to_struct(json!({"fft_size": 0}));
    settings.fields.insert(
        "fft_size".into(),
        Value { kind: Some(Kind::NumberValue(f64::NAN)) },
    );
    let composition = composition(
        vec![symbol("analyze", "Analyze", "catalog/rf-analyze", SymbolKind::Extractor, settings)],
        vec![],
    );
    assert!(!resolve(&composition).deployable);
}

#[test]
fn a_schema_violation_is_reported_on_the_setting_before_deployment() {
    let composition = composition(
        vec![symbol(
            "rx",
            "RF receiver",
            "catalog/receiver",
            SymbolKind::Service,
            to_struct(json!({"bindings": {"lab": {"backend": "radio", "sample_rates_hz": [12], "gains_db": {"lna": 99}}}})),
        )],
        vec![],
    );
    let plan = resolve(&composition);
    assert!(!plan.deployable);
    let violations: Vec<_> = plan
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "schema_violation")
        .collect();
    for path in ["/bindings/lab/backend", "/bindings/lab/sample_rates_hz/0", "/bindings/lab/gains_db/lna"] {
        assert!(
            violations.iter().any(|diagnostic| diagnostic.message.contains(path)),
            "{path} missing from {violations:#?}"
        );
    }
    assert!(violations.iter().all(|diagnostic| {
        diagnostic.anchor.as_ref().and_then(|anchor| anchor.target.clone())
            == Some(crate::proto::anchor::Target::SettingName("bindings".into()))
    }));
}

#[test]
fn a_native_service_without_a_readable_schema_is_not_deployable() {
    let composition = composition(
        vec![symbol("rx", "RF receiver", "catalog/receiver", SymbolKind::Service, to_struct(receiver_settings()))],
        vec![],
    );
    let plan = super::manifest::resolve_with_components(&composition, &catalog::test_component_map());
    assert!(!plan.deployable);
    assert!(plan.diagnostics.iter().any(|diagnostic| diagnostic.code == "configuration_schema_unavailable"));
    assert!(!test_schemas().is_empty());
}

#[test]
fn catalog_object_defaults_reach_the_client_intact() {
    let value = json!({"bindings": {"rx": {"rates": [1, 2.5], "on": true}}});
    assert_eq!(from_prost(&to_prost(&value)), value);
    // A list keeps non-text items.
    let list = to_prost(&json!([1, "a", {"b": []}]));
    let Some(Kind::ListValue(ListValue { values })) = list.kind else { panic!() };
    assert_eq!(values.len(), 3);
}

#[test]
fn links_lower_to_declared_routes_on_real_contracts() {
    let composition = composition(
        vec![
            symbol("rx", "RF receiver", "catalog/receiver", SymbolKind::Service, to_struct(receiver_settings())),
            symbol("analyze", "Analyze", "catalog/rf-analyze", SymbolKind::Extractor, Struct::default()),
        ],
        vec![Link {
            id: "capture".into(),
            from_symbol_id: "rx".into(),
            to_symbol_id: "analyze".into(),
            from_port: "rf.capture.v1".into(),
            to_port: "capture".into(),
        }],
    );
    let lowering = lower_with_components(&composition, &catalog::test_component_map()).unwrap();
    assert!(lowering.source.contains("writes: [rf.capture.v1, rf.iq.v1]"), "{}", lowering.source);
    assert!(
        lowering.source.contains("from: rf-receiver, to: analyze, contract: rf.capture.v1, delivery: direct"),
        "{}",
        lowering.source
    );
    let manifest = valang::compile(&lowering.source, catalog::compile_options()).unwrap();
    assert_eq!(manifest.worlds[0].routes.len(), 1);

    // It lowers, but is honestly not deployable: rf-analyze needs its capture
    // and IQ in one job, and routes deliver one output per job.
    let plan = resolve(&composition);
    assert!(!plan.deployable);
    assert!(
        plan.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "multi_input_join_unavailable")
    );
}

#[test]
fn a_binding_keyed_by_its_symbol_id_reaches_the_runtime_under_the_system_name() {
    let binding = receiver_settings()["bindings"]["lab_1"].clone();
    let keyed = |key: &str| to_struct(json!({ "bindings": { key: binding.clone() } }));
    for (settings, expected) in [
        // Vux keys a new binding by the stable symbol id; the system is named from the label.
        (keyed("sym_rx"), "rf-receiver"),
        // Any other key is the author's and stays as written.
        (keyed("lab_1"), "lab_1"),
    ] {
        let composition = composition(
            vec![symbol("sym_rx", "RF receiver", "catalog/receiver", SymbolKind::Service, settings)],
            vec![],
        );
        let (manifest, mut deployments) = plans_for(&composition);
        valled::deploy::planner::attach_native_services(&manifest, &mut deployments, &[catalog::test_native_receiver()]).unwrap();
        let native = deployments[0]
            .runners
            .iter()
            .find_map(|runner| runner.service.as_ref()?.native.as_ref())
            .unwrap();
        assert_eq!(native.configuration["bindings"], json!({ expected: binding.clone() }));
    }
}
