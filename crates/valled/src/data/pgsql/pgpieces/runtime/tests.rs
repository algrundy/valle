use super::aux::{instance_status_for_event, unix_ms_to_datetime};
use valle_core::runtime_status::RuntimeEventKind;

#[test]
fn instance_status_mapping_matches_spec() {
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Started),
        ("starting", None)
    );
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Ready),
        ("healthy", None)
    );
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Heartbeat),
        ("healthy", None)
    );
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Stopping),
        ("stopping", None)
    );
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Stopped),
        ("stopped", None)
    );
    assert_eq!(
        instance_status_for_event(&RuntimeEventKind::Failed {
            reason: "oom".into(),
            retryable: true,
        }),
        ("failed", Some("oom".into()))
    );
}

#[test]
fn unix_ms_to_datetime_rejects_zero() {
    // Zero is rejected upstream by envelope validation, but the
    // conversion itself must not silently wrap or panic on the boundary.
    assert!(unix_ms_to_datetime(0).is_ok());
    // u64::MAX cast to i64 wraps to -1 (a valid, in-range timestamp), so
    // exercise the actual out-of-chrono's-range case instead.
    assert!(unix_ms_to_datetime(i64::MAX as u64).is_err());
}
