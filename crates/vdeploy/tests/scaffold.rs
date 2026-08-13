use object_store::memory::InMemory;
use vdeploy::{
    compile,
    //compose::{self, ComposeOptions},
    plan::VactDevPlan,
    publish,
};

fn compiled() -> vdeploy::CompiledPlan {
    let vactp = VactDevPlan {
        subsystem_id: "csv-demo".into(),
        lane_id: "extract".into(),
        component_id: "virgil.csv-to-json".into(),
        component_version: "0.1.0".into(),
        input_contract: "document.csv".into(),
        output_contract: "records.csv.json".into(),
        input_subject: "virgil.csv-demo.jobs".into(),
        output_subject: "virgil.csv-demo.results".into(),
        audit_subject: "virgil.audit.csv-demo".into(),
    };
    let plan = vactp.build().unwrap();

    compile(&serde_json::to_vec_pretty(&plan).unwrap()).unwrap()
}



#[test]
fn compilation_is_canonical_and_content_addressed() {
    let vactp = VactDevPlan {
        subsystem_id: "csv-demo".into(),
        lane_id: "extract".into(),
        component_id: "virgil.csv-to-json".into(),
        component_version: "0.1.0".into(),
        input_contract: "document.csv".into(),
        output_contract: "records.csv.json".into(),
        input_subject: "virgil.csv-demo.jobs".into(),
        output_subject: "virgil.csv-demo.results".into(),
        audit_subject: "virgil.audit.csv-demo".into(),
    };
    let plan = vactp.build().unwrap();
    let compact = compile(&serde_json::to_vec(&plan).unwrap()).unwrap();
    let pretty = compile(&serde_json::to_vec_pretty(&plan).unwrap()).unwrap();
    assert_eq!(compact.digest, pretty.digest);
    assert_eq!(compact.object_key(), pretty.object_key());
    assert!(compact.object_key().starts_with("deployments/csv-demo/"));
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
