//! The palette, and the only place that knows what a palette entry becomes.
//!
//! The client receives `ref`, a label, ports and settings — an opaque handle
//! and enough to draw with. It never receives the component this installs,
//! the pool it runs on, or anything else that would let a frontend start
//! having opinions about deployment. Adding a piece to the product means
//! adding a row here and nothing else.

use valang::{CompileOptions, LanguageProfile};

use crate::proto::{
    CatalogEntry, Port as ProtoPort, SettingField as ProtoSettingField, SettingKind, SymbolKind,
};

pub struct Port {
    pub name: &'static str,
    pub label: &'static str,
    /// What crosses this port, in the words a person would use. Also what
    /// the palette matches on when offering downstream pieces.
    pub carries: &'static str,
    pub required: bool,
}

pub struct SettingField {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: SettingKind,
    pub required: bool,
    pub help: &'static str,
    pub choices: &'static [&'static str],
}

pub struct CatalogItem {
    pub reference: &'static str,
    pub label: &'static str,
    pub summary: &'static str,
    pub kind: SymbolKind,
    pub consumes: &'static [Port],
    pub produces: &'static [Port],
    pub settings: &'static [SettingField],

    // --- server-only, never serialized ------------------------------------
    /// The signed component release this entry installs.
    pub component: &'static str,
    /// The `role` recorded for observability.
    pub role: &'static str,
    /// Which execution pool the work lands on.
    pub pool: &'static str,
    /// Whether this stays running rather than executing per unit of work.
    pub resident: bool,
    pub available: bool,
    pub unavailable_reason: &'static str,
}

impl CatalogItem {
    pub fn to_proto(&self) -> CatalogEntry {
        CatalogEntry {
            r#ref: self.reference.into(),
            label: self.label.into(),
            summary: self.summary.into(),
            kind: self.kind as i32,
            consumes: self.consumes.iter().map(port).collect(),
            produces: self.produces.iter().map(port).collect(),
            settings: self.settings.iter().map(setting).collect(),
            available: self.available,
            unavailable_reason: self.unavailable_reason.into(),
        }
    }
}

fn port(port: &Port) -> ProtoPort {
    ProtoPort {
        name: port.name.into(),
        label: port.label.into(),
        carries: port.carries.into(),
        required: port.required,
    }
}

fn setting(field: &SettingField) -> ProtoSettingField {
    ProtoSettingField {
        name: field.name.into(),
        label: field.label.into(),
        kind: field.kind as i32,
        required: field.required,
        help: field.help.into(),
        choices: field
            .choices
            .iter()
            .map(|choice| (*choice).into())
            .collect(),
    }
}

pub static ITEMS: &[CatalogItem] = &[
    CatalogItem {
        reference: "catalog/sec-edgar-target",
        label: "SEC filings",
        summary: "Watches EDGAR for new filings by the companies you track.",
        kind: SymbolKind::Target,
        consumes: &[],
        produces: &[Port {
            name: "documents",
            label: "Documents",
            carries: "filing documents",
            required: false,
        }],
        settings: &[
            SettingField {
                name: "forms",
                label: "Forms",
                kind: SettingKind::TextList,
                required: true,
                help: "Which filing forms to collect, e.g. 10-K.",
                choices: &[],
            },
            SettingField {
                name: "companies",
                label: "Companies",
                kind: SettingKind::TextList,
                required: false,
                help: "Leave empty to follow every company in the space.",
                choices: &[],
            },
        ],
        component: "virgil:sec-edgar-target@1.0.0",
        role: "target",
        pool: "network",
        resident: false,
        available: true,
        unavailable_reason: "",
    },
    CatalogItem {
        reference: "catalog/filing-extractor",
        label: "Extract 10-K",
        summary: "Pulls structured financial records out of a filing.",
        kind: SymbolKind::Extractor,
        consumes: &[Port {
            name: "documents",
            label: "Documents",
            carries: "filing documents",
            required: true,
        }],
        produces: &[
            Port {
                name: "records",
                label: "Records",
                carries: "financial records",
                required: false,
            },
            Port {
                name: "text",
                label: "Searchable text",
                carries: "document text",
                required: false,
            },
        ],
        settings: &[SettingField {
            name: "sections",
            label: "Sections",
            kind: SettingKind::TextList,
            required: false,
            help: "Restrict extraction to named sections.",
            choices: &[],
        }],
        component: "virgil:sec-filing-extractor@1.0.0",
        role: "extractor",
        pool: "documents",
        resident: false,
        available: true,
        unavailable_reason: "",
    },
    CatalogItem {
        reference: "catalog/fact-compiler",
        label: "Annual revenue",
        summary: "Turns extracted records into a cited, durable claim.",
        kind: SymbolKind::Fact,
        consumes: &[Port {
            name: "records",
            label: "Records",
            carries: "financial records",
            required: true,
        }],
        produces: &[Port {
            name: "facts",
            label: "Facts",
            carries: "facts",
            required: false,
        }],
        settings: &[
            SettingField {
                name: "concept",
                label: "Concept",
                kind: SettingKind::Text,
                required: true,
                help: "The reported concept this fact is built from.",
                choices: &[],
            },
            SettingField {
                name: "identity",
                label: "Identity",
                kind: SettingKind::TextList,
                required: true,
                help: "Fields that make one fact distinct from another.",
                choices: &[],
            },
        ],
        component: "virgil:fact-compiler@1.0.0",
        role: "fact-compiler",
        pool: "facts",
        resident: false,
        available: true,
        unavailable_reason: "",
    },
    CatalogItem {
        reference: "catalog/text-indexer",
        label: "Filing index",
        summary: "Makes document text searchable.",
        kind: SymbolKind::Indexer,
        consumes: &[Port {
            name: "text",
            label: "Text",
            carries: "document text",
            required: true,
        }],
        produces: &[Port {
            name: "index",
            label: "Index",
            carries: "a search index",
            required: false,
        }],
        settings: &[SettingField {
            name: "analyzer",
            label: "Analyzer",
            kind: SettingKind::Choice,
            required: false,
            help: "How text is tokenised before indexing.",
            choices: &["standard", "english", "raw"],
        }],
        component: "virgil:tantivy-indexer@1.0.0",
        role: "indexer",
        pool: "search",
        resident: false,
        available: true,
        unavailable_reason: "",
    },
    CatalogItem {
        reference: "catalog/fact-store",
        label: "Fact store",
        summary: "Keeps compiled facts queryable. Stays running.",
        kind: SymbolKind::Service,
        consumes: &[Port {
            name: "facts",
            label: "Facts",
            carries: "facts",
            required: true,
        }],
        produces: &[],
        settings: &[SettingField {
            name: "retention_days",
            label: "Retention (days)",
            kind: SettingKind::Number,
            required: false,
            help: "How long superseded facts stay readable.",
            choices: &[],
        }],
        component: "virgil:fact-store@1.0.0",
        role: "service",
        pool: "facts",
        resident: true,
        available: true,
        unavailable_reason: "",
    },
    CatalogItem {
        reference: "catalog/tantivy",
        label: "Tantivy",
        summary: "Serves search over an index. Stays running.",
        kind: SymbolKind::Service,
        consumes: &[Port {
            name: "index",
            label: "Index",
            carries: "a search index",
            required: true,
        }],
        produces: &[],
        settings: &[],
        component: "virgil:tantivy-service@1.0.0",
        role: "service",
        pool: "search",
        resident: true,
        available: true,
        unavailable_reason: "",
    },
];

pub fn find(reference: &str) -> Option<&'static CatalogItem> {
    ITEMS.iter().find(|item| item.reference == reference)
}

/// Content address of the palette. A plan echoes it so a client holding a
/// stale palette can tell, rather than silently composing against pieces the
/// server no longer offers.
pub fn digest() -> String {
    let mut hasher = blake3::Hasher::new();
    for item in ITEMS {
        hasher.update(item.reference.as_bytes());
        hasher.update(item.component.as_bytes());
        hasher.update(item.pool.as_bytes());
        for port in item.consumes.iter().chain(item.produces) {
            hasher.update(port.name.as_bytes());
            hasher.update(port.carries.as_bytes());
        }
        for field in item.settings {
            hasher.update(field.name.as_bytes());
        }
    }
    hasher.finalize().to_hex().to_string()
}

pub fn compile_options() -> CompileOptions {
    CompileOptions::system(LanguageProfile::Valle)
}
