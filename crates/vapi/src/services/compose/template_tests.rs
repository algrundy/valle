//! Mission Mode produces ordinary saved blueprints, and switching interfaces
//! never drops settings.

use std::sync::Arc;

use serde_json::json;
use tonic::Request;

use super::*;
use crate::{
    catalog::{json_to_struct, struct_to_json},
    proto::{ApplyTemplateRequest, LoadCompositionRequest, ReadTemplateParametersRequest},
};

/// The built-in Sensing Array pack, with `catalog/vrf` played by the test
/// receiver descriptor.
fn api() -> ComposerApi {
    let mut vrf = crate::catalog::test_native_receiver();
    vrf.service_id = valle_core::components::ComponentId::declared("sact.vrf").unwrap();
    vrf.catalog.reference = "catalog/vrf".into();
    ComposerApi::new(crate::AppState::default())
        .with_packs(Arc::new(crate::packs::PackRegistry::built_in(&[vrf]).unwrap()))
}

fn apply(parameters: serde_json::Value, base_revision: u64) -> Request<ApplyTemplateRequest> {
    Request::new(ApplyTemplateRequest {
        space_id: "valle:public".into(),
        composition_id: "rf-capture".into(),
        title: String::new(),
        pack_id: "sensing-array".into(),
        template_id: "rf-bounded-capture".into(),
        parameters: Some(json_to_struct(parameters.as_object().unwrap())),
        base_revision,
    })
}

async fn load(api: &ComposerApi, revision: u64) -> crate::proto::CompositionDocument {
    api.load_composition(Request::new(LoadCompositionRequest {
        space_id: "valle:public".into(),
        composition_id: "rf-capture".into(),
        revision,
    }))
    .await
    .unwrap()
    .into_inner()
}

fn binding(document: &crate::proto::CompositionDocument) -> serde_json::Value {
    let composition = document.composition.as_ref().unwrap();
    let settings = struct_to_json(composition.symbols[0].settings.as_ref().unwrap());
    settings["bindings"]["receiver"].clone()
}

#[tokio::test]
async fn mission_parameters_become_a_saved_blueprint_inspectable_in_the_builder() {
    let api = api();
    let response = api
        .apply_template(apply(
            json!({"backend": "hackrf", "serial": "a06063c8", "sample_rates_hz": [2000000, 10000000], "minimum_hz": 1000000.5}),
            0,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(!response.conflict);
    assert_eq!(response.revision, 1);

    // Engineering Mode opens the same saved revision: one vrf symbol whose
    // binding holds both the template defaults and the mission parameters.
    let document = load(&api, 1).await;
    let composition = document.composition.as_ref().unwrap();
    assert_eq!(composition.symbols.len(), 1);
    assert_eq!(composition.symbols[0].catalog_ref, "catalog/vrf");
    let receiver = binding(&document);
    assert_eq!(receiver["backend"], json!("hackrf"));
    assert_eq!(receiver["sample_rates_hz"], json!([2000000, 10000000]));
    assert_eq!(receiver["minimum_hz"], json!(1000000.5));
    assert_eq!(receiver["output"]["bucket"], json!("rf-evidence"));
    assert_eq!(
        struct_to_json(composition.settings.as_ref().unwrap())["scope"],
        json!("public")
    );

    // The same plan the builder would show; the test schema accepts it.
    let plan = response.plan.unwrap();
    assert!(
        plan.diagnostics.iter().all(|diagnostic| diagnostic.code != "unsupported_setting_value"),
        "{:#?}",
        plan.diagnostics
    );
}

#[tokio::test]
async fn returning_to_mission_mode_keeps_engineering_settings() {
    let api = api();
    api.apply_template(apply(json!({"backend": "fixture"}), 0))
        .await
        .unwrap();

    // Engineering Mode edits an advanced setting the form does not own, and
    // sets a backend value the form's enum cannot express.
    let mut composition = load(&api, 1).await.composition.unwrap();
    let mut settings = struct_to_json(composition.symbols[0].settings.as_ref().unwrap());
    settings["bindings"]["receiver"]["gains_db"] = json!({"LNA": 16.5, "VGA": 20});
    settings["bindings"]["receiver"]["serial"] = json!("bench serial");
    composition.symbols[0].settings = Some(json_to_struct(&settings));
    let saved = api
        .save_composition(Request::new(crate::proto::SaveCompositionRequest {
            composition: Some(composition),
            layout: None,
            base_revision: 1,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(saved.revision, 2);

    // Mission Mode reopens on revision 2 and sees what Engineering left,
    // flagged where the form cannot express it.
    let read = api
        .read_template_parameters(Request::new(ReadTemplateParametersRequest {
            space_id: "valle:public".into(),
            composition_id: "rf-capture".into(),
            pack_id: "sensing-array".into(),
            template_id: "rf-bounded-capture".into(),
            revision: 0,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(read.revision, 2);
    assert_eq!(read.advanced_parameters, vec!["serial".to_owned()]);

    // Changing only the band keeps the gains and the advanced serial.
    let applied = api
        .apply_template(apply(json!({"minimum_hz": 90000000}), 2))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(applied.revision, 3);
    let receiver = binding(&load(&api, 3).await);
    assert_eq!(receiver["minimum_hz"], json!(90000000));
    assert_eq!(receiver["gains_db"], json!({"LNA": 16.5, "VGA": 20}));
    assert_eq!(receiver["serial"], json!("bench serial"));
}

#[tokio::test]
async fn a_stale_form_conflicts_instead_of_overwriting() {
    let api = api();
    api.apply_template(apply(json!({}), 0)).await.unwrap();
    api.apply_template(apply(json!({"backend": "rtlsdr"}), 1))
        .await
        .unwrap();
    let stale = api
        .apply_template(apply(json!({"backend": "hackrf"}), 1))
        .await
        .unwrap()
        .into_inner();
    assert!(stale.conflict);
    assert_eq!(binding(&load(&api, 0).await)["backend"], json!("rtlsdr"));
}

#[tokio::test]
async fn an_invalid_mission_parameter_is_refused_with_its_name() {
    let error = api()
        .apply_template(apply(json!({"maximum_duration_ms": 120000}), 0))
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::InvalidArgument);
    assert!(error.message().contains("maximum_duration_ms"), "{}", error.message());
}
