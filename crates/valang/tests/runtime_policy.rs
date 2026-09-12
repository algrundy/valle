//! Acceptance tests for the baseline-centered replica capacity model:
//! `runtime: { concurrency, replicas: { baseline, elasticity, zero } }`.

use valang::{
    CompileOptions, LanguageProfile, ReplicaElasticity, RuntimeLane, ScaleToZeroPolicy, compile,
};

fn system_with_runtime(runtime_block: &str) -> String {
    format!(
        r#"
system extract-sec-filings {{
    version: 1.0.0
    uses: virgil:sec-document-extractor@1.0.0
{runtime_block}
}}
"#
    )
}

fn compile_system(runtime_block: &str) -> Result<valang::ValangManifest, valang::CompileError> {
    compile(
        &system_with_runtime(runtime_block),
        CompileOptions::system(LanguageProfile::Valle),
    )
}

#[test]
fn runtime_omitted_defaults_to_a_fixed_single_replica() {
    let manifest = compile_system("").unwrap();
    let policy = &manifest.systems[0].runtime;
    assert_eq!(policy.concurrency, 1);
    assert_eq!(policy.replicas.baseline, 1);
    assert_eq!(
        policy.replicas.elasticity,
        ReplicaElasticity { down: 0, up: 0 }
    );
    assert_eq!(
        policy.replicas.zero,
        ScaleToZeroPolicy {
            allowed: false,
            after_idle_ms: None
        }
    );
    assert_eq!(policy.replicas.minimum().unwrap(), 1);
    assert_eq!(policy.replicas.maximum().unwrap(), 1);
}

#[test]
fn symmetric_elasticity_derives_a_symmetric_band() {
    let manifest = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 2, up: 2 }
        }
    }
"#,
    )
    .unwrap();
    let replicas = &manifest.systems[0].runtime.replicas;
    assert_eq!(replicas.minimum().unwrap(), 1);
    assert_eq!(replicas.maximum().unwrap(), 5);
}

#[test]
fn asymmetric_elasticity_derives_an_asymmetric_band() {
    let manifest = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 2, up: 4 }
        }
    }
"#,
    )
    .unwrap();
    let replicas = &manifest.systems[0].runtime.replicas;
    assert_eq!(replicas.minimum().unwrap(), 1);
    assert_eq!(replicas.maximum().unwrap(), 7);
}

#[test]
fn downward_elasticity_equal_to_baseline_requires_zero_allowed() {
    let manifest = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 3, up: 2 }
            zero: { allowed: true, after-idle: 10m }
        }
    }
"#,
    )
    .unwrap();
    let replicas = &manifest.systems[0].runtime.replicas;
    assert_eq!(replicas.minimum().unwrap(), 0);
    assert_eq!(replicas.maximum().unwrap(), 5);
    assert!(replicas.zero.allowed);
    assert_eq!(replicas.zero.after_idle_ms, Some(600_000));
}

#[test]
fn downward_elasticity_greater_than_baseline_is_rejected() {
    let error = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 4, up: 0 }
        }
    }
"#,
    )
    .expect_err("down > baseline must not silently clamp to zero");
    assert!(error.message.contains("exceeds baseline"));
}

#[test]
fn upward_elasticity_overflow_is_rejected() {
    let error = compile_system(&format!(
        r#"
    runtime: {{
        replicas: {{
            baseline: {}
            elasticity: {{ down: 0, up: {} }}
        }}
    }}
"#,
        u32::MAX,
        u32::MAX
    ))
    .expect_err("baseline + up overflowing u32 must not silently saturate");
    assert!(error.message.contains("overflows"));
}

#[test]
fn zero_allowed_with_idle_duration_is_accepted() {
    let manifest = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 3, up: 2 }
            zero: { allowed: true, after-idle: 10m }
        }
    }
"#,
    )
    .unwrap();
    assert_eq!(
        manifest.systems[0].runtime.replicas.zero.after_idle_ms,
        Some(600_000)
    );
}

#[test]
fn zero_allowed_without_idle_duration_is_rejected() {
    let error = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 3, up: 2 }
            zero: { allowed: true }
        }
    }
"#,
    )
    .expect_err("zero.allowed without after-idle must be rejected");
    assert!(error.message.contains("after-idle"));
}

#[test]
fn zero_reached_without_explicit_authorization_is_rejected() {
    // down == baseline reaches zero, but zero.allowed defaults to false —
    // reaching zero must never be inferred from arithmetic alone.
    let error = compile_system(
        r#"
    runtime: {
        replicas: {
            baseline: 3
            elasticity: { down: 3, up: 2 }
        }
    }
"#,
    )
    .expect_err("zero must be explicitly authorized, not inferred");
    assert!(error.message.contains("zero.allowed"));
}

#[test]
fn service_lane_defaults_scale_to_zero_disallowed() {
    let source = r#"
system fact-store {
    version: 1.0.0
    uses: virgil:fact-store@1.0.0
    lane: service
    reads: [facts]
}
"#;
    let manifest = compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    assert_eq!(manifest.systems[0].runtime_lane, RuntimeLane::Service);
    assert!(!manifest.systems[0].runtime.replicas.zero.allowed);
    assert_eq!(
        manifest.systems[0].runtime.replicas.zero.after_idle_ms,
        None
    );
}

#[test]
fn runtime_must_be_an_object() {
    let error = compile_system("    runtime: 5").expect_err("runtime must not silently default");
    assert!(error.message.contains("`runtime` must be an object"));
}

#[test]
fn nested_runtime_blocks_must_be_objects() {
    for (runtime, expected_path) in [
        ("    runtime: { replicas: three }", "runtime.replicas"),
        (
            "    runtime: { replicas: { elasticity: false } }",
            "runtime.replicas.elasticity",
        ),
        (
            "    runtime: { replicas: { zero: disabled } }",
            "runtime.replicas.zero",
        ),
    ] {
        let error =
            compile_system(runtime).expect_err("nested runtime block must not silently default");
        assert!(error.message.contains(expected_path), "{}", error.message);
        assert!(
            error.message.contains("must be an object"),
            "{}",
            error.message
        );
    }
}

#[test]
fn unknown_runtime_fields_are_rejected() {
    for (runtime, expected_path) in [
        ("    runtime: { concurreny: 8 }", "runtime.concurreny"),
        (
            "    runtime: { replicas: { basline: 3 } }",
            "runtime.replicas.basline",
        ),
        (
            "    runtime: { replicas: { elasticity: { upp: 2 } } }",
            "runtime.replicas.elasticity.upp",
        ),
        (
            "    runtime: { replicas: { zero: { allow: true } } }",
            "runtime.replicas.zero.allow",
        ),
    ] {
        let error = compile_system(runtime).expect_err("runtime typo must not be ignored");
        assert!(error.message.contains(expected_path), "{}", error.message);
    }
}
