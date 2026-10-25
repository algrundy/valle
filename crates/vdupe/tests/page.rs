mod page_common;
use page_common::*;
use vcapture::page::{PageMethod, capture_id};

#[test]
fn identity_collapses_one_observation_and_splits_windows() {
    let dir = tempdir();
    let a = authority(dir.path(), "unit");
    let first = job("/index.html", "2026-09-30T14:00:00Z");
    let key = a.key(&first).unwrap();

    // Retries / duplicate submissions of one observation: same key, even with
    // a different producer correlation ref.
    let mut retry = first.clone();
    retry.producer_ref = Some("attempt-2".into());
    assert_eq!(key, a.key(&retry).unwrap());

    // Same URL, later observation window: new work, new capture.
    let later = job("/index.html", "2026-09-30T15:00:00Z");
    assert_ne!(key, a.key(&later).unwrap());
    assert_ne!(
        capture_id(&key).unwrap(),
        capture_id(&a.key(&later).unwrap()).unwrap()
    );

    // Representation-affecting choices are part of identity.
    for changed in [
        {
            let mut j = first.clone();
            j.method = PageMethod::Head;
            j
        },
        {
            let mut j = first.clone();
            j.user_agent_profile = "other".into();
            j
        },
        {
            let mut j = first.clone();
            j.capture_policy = "other".into();
            j
        },
        job("/index.html?page=2", "2026-09-30T14:00:00Z"),
    ] {
        assert_ne!(key, a.key(&changed).unwrap());
    }
    let mut revised = a.clone();
    revised.dataset_revision = "pages-v2".into();
    assert_ne!(key, revised.key(&first).unwrap());
}

#[test]
fn submissions_must_be_signed_by_a_granted_producer() {
    let dir = tempdir();
    let loaded = authority(dir.path(), "unit").load().unwrap();
    let s = submission(vec![job("/a", "w1"), job("/a", "w1"), job("/b", "w1")]);
    let (payload, signature) = signed(&s);
    let prepared = loaded.prepare(&payload, Some(&signature)).unwrap();
    assert_eq!(prepared.len(), 3);
    assert_eq!(prepared[0].key(), prepared[1].key());

    assert!(loaded.prepare(&payload, None).is_err(), "unsigned");
    let mut tampered = payload.clone();
    let position = tampered.windows(2).position(|w| w == b"/a").unwrap();
    tampered[position + 1] = b'c';
    assert!(
        loaded.prepare(&tampered, Some(&signature)).is_err(),
        "tampered"
    );
    let forged = vcapture::page::sign_submission(&[9u8; 32], &payload).unwrap();
    assert!(
        loaded.prepare(&payload, Some(&forged)).is_err(),
        "wrong key"
    );

    let mut unknown = s.clone();
    unknown.producer_id = "someone-else".into();
    let (payload, signature) = signed(&unknown);
    assert!(
        loaded.prepare(&payload, Some(&signature)).is_err(),
        "unknown producer"
    );
}

#[test]
fn grants_restrict_names_a_producer_may_select() {
    let dir = tempdir();
    let loaded = authority(dir.path(), "unit").load().unwrap();
    for mutate in [
        |j: &mut vcapture::page::PageFetchJob| j.target = "internal-admin".into(),
        |j: &mut vcapture::page::PageFetchJob| j.user_agent_profile = "impersonate".into(),
        |j: &mut vcapture::page::PageFetchJob| j.capture_policy = "no-limits".into(),
        |j: &mut vcapture::page::PageFetchJob| j.instruction.revision = 2,
    ] {
        let mut j = job("/a", "w1");
        mutate(&mut j);
        let (payload, signature) = signed(&submission(vec![job("/ok", "w1"), j]));
        assert!(
            loaded.prepare(&payload, Some(&signature)).is_err(),
            "one unauthorized job rejects the whole submission"
        );
    }
}

#[test]
fn raw_json_cannot_add_origin_or_credential_fields() {
    let dir = tempdir();
    let loaded = authority(dir.path(), "unit").load().unwrap();
    let mut value = serde_json::to_value(submission(vec![job("/a", "w1")])).unwrap();
    value["jobs"][0]["origin"] = "https://169.254.169.254".into();
    let payload = serde_json::to_vec(&value).unwrap();
    let signature = vcapture::page::sign_submission(KEY, &payload).unwrap();
    assert!(loaded.prepare(&payload, Some(&signature)).is_err());
}

#[test]
fn key_files_must_be_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir();
    let a = authority(dir.path(), "unit");
    let path = &a.producers[PRODUCER].key_file;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(a.clone().load().is_err());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(path, b"short").unwrap();
    assert!(a.load().is_err());
}

#[test]
fn loaded_authority_debug_omits_keys() {
    let dir = tempdir();
    let loaded = authority(dir.path(), "unit").load().unwrap();
    let debug = format!("{loaded:?}");
    assert!(!debug.contains(std::str::from_utf8(KEY).unwrap()));
}

#[test]
fn example_authority_and_submission_are_valid() {
    let authority: vdupe::page::PageAuthority =
        serde_json::from_str(include_str!("../examples/page-authority.example.json")).unwrap();
    authority.validate().unwrap();
    let submission: vcapture::page::PageFetchSubmission =
        serde_json::from_str(include_str!("../examples/page-submission.example.json")).unwrap();
    submission.validate().unwrap();
    let grant = &authority.producers[&submission.producer_id];
    for job in &submission.jobs {
        assert!(grant.targets.contains(&job.target));
        authority.key(job).unwrap();
    }
}
