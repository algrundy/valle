# gumpla-pad

Thin runtime worker for Gumlang fact composition.

Current V1 path:

```text
.gum file
  -> gumpla-pad opens declared local sources
  -> gumlang binds rows and emits FactRecord values
  -> gumpla-pad writes canonical facts.csv
  -> gumpla-chwrite loads ClickHouse
```

The old enriched-TSV pad model is now legacy. Joins live in Gumlang because
joins define fact semantics. Source parsing/storage metadata will later come
from a registry; for the local runner, delimiters are inferred from extension:
`.tsv/.txt` = tab, `.psv` = pipe, otherwise comma.

Run:

```bash
cargo run -p gumpla-pad -- run-gum path/to/file.gum --out target/facts.csv
```
