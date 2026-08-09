use object_store::memory::InMemory;
use vdeploy::{
    compile,
    compose::{self, ComposeOptions},
    plan::VactDevPlan,
    publish,
};

fn compiled() -> vdeploy::CompiledPlan {
    let plan = VactDevPlan::default().build().unwrap();
    compile(&serde_json::to_vec_pretty(&plan).unwrap()).unwrap()
}

#[test]
fn vact_plan_matches_the_existing_release_contracts() {
    let plan = VactDevPlan::default().build().unwrap();
    let stage = &plan.subsystem.pipeline.stages[0];
    assert_eq!(stage.component.id.as_str(), "virgil.csv-to-json");
    assert_eq!(stage.component.version.as_ref().unwrap().as_str(), "0.1.0");
    assert!(stage.accepts.iter().any(|id| id.as_str() == "document.csv"));
    assert!(
        stage
            .emits
            .iter()
            .any(|id| id.as_str() == "records.csv.json")
    );
}

#[test]
fn compilation_is_canonical_and_content_addressed() {
    let plan = VactDevPlan::default().build().unwrap();
    let compact = compile(&serde_json::to_vec(&plan).unwrap()).unwrap();
    let pretty = compile(&serde_json::to_vec_pretty(&plan).unwrap()).unwrap();
    assert_eq!(compact.digest, pretty.digest);
    assert_eq!(compact.object_key(), pretty.object_key());
    assert!(compact.object_key().starts_with("deployments/csv-demo/"));
}

#[test]
fn compose_pins_the_exact_plan_digest_and_defaults_to_check() {
    let compiled = compiled();
    let reference = compiled.reference("primary", "virgil-plans");
    let yaml = compose::render(&reference, &ComposeOptions::default()).unwrap();
    assert!(yaml.contains(&compiled.digest));
    assert!(yaml.contains(&compiled.object_key()));
    assert!(yaml.contains("- check"));
    assert!(!yaml.contains("AWS_SECRET_ACCESS_KEY"));
}

#[tokio::test]
async fn publisher_writes_the_canonical_plan_blob() {
    use object_store::{ObjectStoreExt, path::Path};
    let compiled = compiled();
    let store = InMemory::new();
    let reference = publish::publish(&store, &compiled, "virgil-plans")
        .await
        .unwrap();
    let actual = store
        .get(&Path::parse(&reference.key).unwrap())
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(actual.as_ref(), compiled.bytes.as_slice());
    assert_eq!(reference.digest, compiled.digest);
}
