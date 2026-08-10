# Virlang

Virlang compiles immutable declarations of intent into deterministic BLAKE3-
bound manifests. It has a small hand-written parser and does not depend on Pest
or another parsing framework.

System-plane Virlang declares sources, component contracts, target/enrichment
lanes, canonical authorities, and disposable projectors. Queries and compares
are workspace-plane user intent and are rejected in system source.

See `SYSTEM.md` for semantics and `examples/municipal-finance.vir` for the full
system flow. The declarations are intentionally flat: this keeps source errors,
declaration digests, reviews, and future partial compilation straightforward.
