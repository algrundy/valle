mod common;
use common::*;
use vdupe::fetch::*;

#[test]
fn cross_run_identity_and_input_binding() {
    let a = authority();
    let mut c = candidate(&a, '3');
    let key = a.key(&c.request).unwrap();
    c.work.job.id = "another-job".into();
    c.work.job.execution.execution_id = "another-run".into();
    c.work.job.execution.trace_id = "another-wallet".into();
    a.prepare(&c).unwrap();
    assert_eq!(key, a.key(&c.request).unwrap());
    c.request = request('4');
    assert_ne!(key, a.key(&c.request).unwrap());
    assert!(
        a.prepare(&c).is_err(),
        "cannot lie about the content of an input object"
    );
}

#[test]
fn namespace_revision_and_representation_are_separate() {
    let a = authority();
    let r = request('3');
    let key = a.key(&r).unwrap();
    for changed in [
        Authority {
            namespace: "other".into(),
            ..a.clone()
        },
        Authority {
            dataset_revision: "raw-v2".into(),
            ..a.clone()
        },
        Authority {
            binding_id: "decode".into(),
            ..a.clone()
        },
    ] {
        assert_ne!(key, changed.key(&r).unwrap());
    }
    let mut changed = r.clone();
    if let FetchOperation::GetTransaction { encoding, .. } = &mut changed.operation {
        *encoding = TransactionEncoding::Base64;
    }
    assert_ne!(key, a.key(&changed).unwrap());
    changed.cluster = "devnet".into();
    assert!(a.key(&changed).is_err());
}

#[test]
fn historical_pages_are_bounded_and_cursor_sensitive() {
    let a = authority();
    let mut page = FetchRequest {
        cluster: a.cluster.clone(),
        operation: FetchOperation::GetSignaturesForAddress {
            address: "1".repeat(32),
            before: "3".repeat(88),
            until: None,
            limit: 1000,
        },
    };
    let key = a.key(&page).unwrap();
    if let FetchOperation::GetSignaturesForAddress { before, .. } = &mut page.operation {
        *before = "4".repeat(88);
    }
    assert_ne!(key, a.key(&page).unwrap());
    if let FetchOperation::GetSignaturesForAddress { before, .. } = &mut page.operation {
        before.clear();
    }
    assert!(
        page.validate().is_err(),
        "latest page must not be permanently claimed"
    );
    let (_, params) = request('3').rpc_call();
    assert_eq!(params[1]["commitment"], "finalized");
}

#[test]
fn authority_pins_destination_descriptor_and_scope() {
    let a = authority();
    let mut c = candidate(&a, '3');
    c.work.tram_id = "elsewhere".into();
    assert!(a.prepare(&c).is_err());
    c = candidate(&a, '3');
    c.work.job.descriptor_ref.as_mut().unwrap().signing_key_id = "untrusted".into();
    assert!(a.prepare(&c).is_err());
    c = candidate(&a, '3');
    c.work.job.execution.deadline_unix_ms = Some(1);
    assert!(a.prepare(&c).is_err());
    let mut bad = a.clone();
    bad.work_subject = "work.>".into();
    assert!(bad.validate().is_err());
    bad.work_subject = a.input_subject.clone();
    assert!(bad.validate().is_err());
}

#[test]
fn envelope_roundtrip_and_batch_validation() {
    let a = authority();
    let b = batch(&a, &['3', '3', '4']);
    let restored: FetchBatch = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
    assert_eq!(restored.prepare(&a).unwrap().len(), 3);
    assert!(batch(&a, &[]).prepare(&a).is_err());
    assert!(batch(&a, &vec!['3'; MAX_BATCH + 1]).prepare(&a).is_err());
    let mut invalid = b.clone();
    invalid.schema_version = 2;
    assert!(invalid.prepare(&a).is_err());
    let mut value = serde_json::to_value(request('3')).unwrap();
    value["operation"]["commitment"] = "processed".into();
    assert!(serde_json::from_value::<FetchRequest>(value).is_err());
}
