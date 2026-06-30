pad
```rust
cargo run -p gumpla-pad -- run ../gumpla-data/sec-shit/sec-pad.yaml
```

csv
```rust
cargo run -p gumpla-ctl export-csv \
--spec ../gumpla-data/sec-gumpla-combined.yaml \
  --input ../gumpla-data/sec-shit/sec2025q1-enriched.tsv \
  --output ../gumpla-data/secq1-2025
```

clickhouse
```rust
cargo run -p gumpla-chwrite -- load-structured \
  --dir /home/alex/dozer-project/gumpla-data/secq1-2025 \
  --url http://localhost:8123 \
  --database gumpla \
  --user gumpla \
  --password gumpla_dev_password \
  --batch-size 10000
```
