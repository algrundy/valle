## ROADMAP

- 0. Pipeline hardening
  - gumpla-pad validation
  - structured config validation
  - strict CSV reader/writer rules
  - bad-row quarantine files
  - row count / entity count / fact count reports
  - date/number parse diagnostics

- 1. Tantivy
  - tweak builds immutable indexes
  - clerk searches + hydrates

- 2. ClickHouse analytics
  - materialized views
  - correlation passes
  - Gumption queries
  - SEC/FEC sanity query pack

- 3. Snoop
  - task audit stream
  - status
  - failures
  - indexing reports
  - import summaries

- 4. Sentiment / signals
  - better document-level classification
  - not core truth

- 5. PDF / image OCR
  - Tesseract path
  - async/on-demand
  - not hot-path

- 6. Security implementations
  - query parameterization audit
  - path traversal checks
  - source allowlists
  - API auth
  - rate limits
  - config safety checks

- 7. Dataset adapters
  - SEC pad configs
  - FEC pad configs
  - Companies House
  - IRS 990
  - URLHaus / Abuse.ch

- 8. Provenance / evidence
  - source artifact links
  - row-level evidence refs
  - import batch IDs
  - reproducible rebuild metadata
