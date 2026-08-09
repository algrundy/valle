# Virlang

Virlang compiles bounded declarations of Virgil intent into deterministic,
typed manifests. It does not execute components, access object storage, hold
credentials, or deploy services.

## Subsystems

The initial deployment vocabulary remains flat enough for the existing parser
while lowering into a strongly typed `SubsystemPlan`:

```virlang
subsystem csv-transform {
    worker: vworker
    replicas: 2
    concurrency: 4
    consumes: [virgil.jobs.csv-transform=>document.csv]
    produces: [virgil.results.csv-transform=>records.csv.json]
    pipeline: [virgil.csv-to-json@0.1.0]
    memory_bytes: 268435456
    cpu_millis: 1000
    artifact_cache_bytes: 268435456
    compiled_cache_bytes: 268435456
    scope: public
    audit_subject: virgil.audit.csv-transform
    audit_failure: buffer
}
```

Subjects are exact declarations and cannot contain NATS wildcards. Pipeline
components require explicit versions. Snoop configuration records intended
audit topology; workers emit observed events at runtime.

