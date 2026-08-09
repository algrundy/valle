# Vartifact

`vartifact` turns an immutable artifact reference into a locally cached,
verified artifact. It is shared infrastructure for Extract, Craft, Tweak and
other Virgil workers; it is not a daemon and does not execute WASM.

```text
proto::SignedObjectRef
        │ subsystem adapter
        ▼
ArtifactReference
        │ authorization + policy
        ▼
stream from MinIO → size/BLAKE3 verification → atomic cache commit
        │
        ▼
VerifiedArtifact ──▶ vrun
```

## Ownership boundary

Vartifact owns immutable retrieval, verification and caching. Virgild selects a
component release and sends an immutable reference. Vrun receives only a
`VerifiedArtifact` and executes it. Vartifact never selects versions, schedules
jobs, consumes NATS messages or interprets Virlang.

`DevelopmentAllowUnsigned` is an intentionally loud bridge for the current
unsigned Vact proof. Production workers must replace it with an implementation
of `ArtifactAuthorizer` backed by the signed `proto::SignedObjectRef` and the
Felix trust policy.

The cache is lock-free at the process-state level: downloads use unique partial
files, verify before publication, and atomically rename into a digest-addressed
final path. Cache hits are rehashed before being returned.
