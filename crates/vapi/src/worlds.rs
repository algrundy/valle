//! Fixture registry for `BuildService`.
//!
//! Every world here is real Valang source, compiled on demand with the
//! actual compiler (see the `valang` crate) — never hand-authored graph
//! JSON. Adding a world to `WORLDS` is the only step needed to make it
//! appear in the builder; nodes, edges, counts, and validity all fall out
//! of compiling the source.

use valang::{CompileOptions, LanguageProfile};

pub struct WorldFixture {
    pub id: &'static str,
    pub label: &'static str,
    pub source: &'static str,
}

/// The real four-system SEC filing pipeline used throughout this project's
/// examples and tests, given the UI label "10-K intelligence".
const SEC_RESEARCH_SOURCE: &str = include_str!("../../valang/examples/newageb.val");

/// A second, smaller world so the Worlds list reflects more than one
/// pipeline. Two systems: a target that fetches filings, and a
/// fact-compiler that scores risk from them.
const MARKET_RISK_SOURCE: &str = r#"
system fetch-market-filings {
    version: 1.0.0
    uses: virgil:sec-edgar-target@1.0.0
    role: target

    on: [tracked-company.changed]

    match: {
        all: [tracked-company]
    }

    reads: [tracked-company]
    writes: [market-filing]
    run-on: network

    bind: {
        targets: tracked-company
        documents: market-filing
    }

    with: {
        forms: [10-Q, 8-K]
        domains: [sec.gov]
    }
}

system score-market-risk {
    version: 1.0.0
    uses: virgil:fact-compiler@1.0.0
    role: fact-compiler

    on: [market-filing.changed]

    match: {
        all: [market-filing]
    }

    reads: [market-filing]
    writes: [risk-score@1.0.0]
    run-on: facts

    bind: {
        documents: market-filing
        facts: risk-score@1.0.0
    }

    rules: {
        identity: [candidate.company-cik]
        amount-usd: candidate.value
    }
}

world market-risk {
    version: 1.0.0
    scope: tenant

    facts: [risk-score@1.0.0]

    systems: [
        fetch-market-filings@1.0.0,
        score-market-risk@1.0.0
    ]
}
"#;

pub const WORLDS: &[WorldFixture] = &[
    WorldFixture {
        id: "sec-research",
        label: "10-K intelligence",
        source: SEC_RESEARCH_SOURCE,
    },
    WorldFixture {
        id: "market-risk",
        label: "Market risk scoring",
        source: MARKET_RISK_SOURCE,
    },
];

pub fn find(world_id: &str) -> Option<&'static WorldFixture> {
    WORLDS.iter().find(|world| world.id == world_id)
}

/// Every fixture is authored on the system plane (`system`/`world`
/// declarations), so all worlds share one set of compile options.
pub fn compile_options() -> CompileOptions {
    CompileOptions::system(LanguageProfile::Valle)
}
