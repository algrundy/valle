# Virgil extract scaffold

This crate preserves the supplied extraction implementation while introducing
the contracts needed for Virlang-directed, provenance-preserving extraction.

## What remains compatible

The existing `ExtractInput`, `ExtractOutput`, `extract_once`, task channel,
CLI, rich-media extractors and web helpers remain available. Existing callers
can continue using the original API while components migrate incrementally.

## New contract path

```text
ArtifactReader
    -> DocumentDecoder
    -> ExtractionEvent (document blocks, tables, metadata)
    -> DocumentAnalyzer
    -> ExtractionCandidate
    -> external system-owned fact compiler
```

An extractor cannot write a canonical Virgil fact through the new interface.
The compatibility adapter converts legacy `ExtractedFact` values into
`ExtractionCandidate` values carrying a validation warning.

## Important boundaries

- `ArtifactReader` allows a MinIO or WARC-backed implementation without giving
  components object-store credentials.
- Complete byte materialization is explicit and bounded. Existing PDF/image
  libraries can still operate while later decoders adopt ranged or streaming
  access.
- `EvidenceLocator` retains artifact, page, byte, character, DOM and bounding
  box coordinates where the decoder can provide them.
- Component descriptors expose stable IDs, revisions, accepted inputs, emitted
  outputs, capabilities, execution class and materialization limits.
- `ExtractionPlan` contains resolved component IDs and revisions. Virlang
  compiles into this model; the extract crate does not parse Virlang.
- `ComponentRegistry` is static. This scaffold does not introduce dynamic
  plugins or ambient component loading.
- Tenant scope enters through `ExtractionContext`, not extractor-controlled
  configuration.

## Implemented in the scaffold

- Core artifact, document, evidence, candidate and event types
- Decoder and analyzer traits
- Static component registry
- Revision-pinned extraction plans
- Native HTML decoder using the existing HTML helpers
- Compatibility adapters for the existing PDF, image and audio extractors
- In-memory event sink for tests and CLI development
- Provenance and component-revision contract tests

## Intentionally unfinished

- The analyzer coordinator that replays document events into selected analyzers
- SEC Inline-XBRL decoding
- DEF 14A analyzers
- Canonical predicate validation and fact compilation
- MinIO/WARC artifact readers
- Checkpoint persistence and cancellation
- Heavy-worker dispatch for OCR and model inference

Those are the next vertical slice. They should be implemented against these
contracts before the final Virlang `extract` syntax is frozen.

## Verify

```sh
cargo fmt --check
cargo test
```

The optional `ocr` feature links to system Tesseract and Leptonica libraries.
Install their development packages before running `cargo test --all-features`;
the default feature set does not require them.
