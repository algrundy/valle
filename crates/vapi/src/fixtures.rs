use std::collections::HashMap;

use prost_types::{Struct, Timestamp, Value, value::Kind as ValueKind};

use crate::proto::{
    DocumentBlock, DocumentBlockKind, DocumentHighlight, DocumentRow, DocumentView, EvidenceAnchor,
    HighlightTone, TableColumn, TableColumnKind, TableRow, TableView, TramComponentSummary,
    TramEdge, TramGraphView, TramNode, ViewEnvelope, ViewKind, XyPoint, XySeries, XyView,
    view_envelope::Data,
};

fn now() -> Option<Timestamp> {
    Some(Timestamp::from(std::time::SystemTime::now()))
}

pub fn all() -> HashMap<i32, ViewEnvelope> {
    [tram_graph(), document(), xy(), table()]
        .into_iter()
        .map(|view| (view.kind, view))
        .collect()
}

pub fn tram_graph() -> ViewEnvelope {
    ViewEnvelope {
        id: "view:graph:whole-foods".into(),
        kind: ViewKind::TramGraph.into(),
        title: "Evidence trams".into(),
        subtitle: "Trams composed from organization, person, source, and document data".into(),
        generated_at: now(),
        query_revision: "query:tram-neighborhood:1".into(),
        data: Some(Data::TramGraph(TramGraphView {
            nodes: vec![
                node(
                    "org:whole-foods",
                    "organization",
                    "Whole Foods",
                    "Target entity",
                    0.50,
                    0.48,
                ),
                node(
                    "org:us-dairy",
                    "organization",
                    "US Dairy",
                    "Supplier",
                    0.20,
                    0.25,
                ),
                node(
                    "person:mara-vale",
                    "person",
                    "Mara Vale",
                    "Executive officer",
                    0.78,
                    0.24,
                ),
                node(
                    "source:sec",
                    "source",
                    "SEC EDGAR",
                    "Regulatory source",
                    0.76,
                    0.74,
                ),
            ],
            edges: vec![
                edge(
                    "edge:supplier",
                    "org:whole-foods",
                    "org:us-dairy",
                    "supplier",
                    &["evidence:5"],
                ),
                edge(
                    "edge:officer",
                    "org:whole-foods",
                    "person:mara-vale",
                    "officer",
                    &["evidence:compensation"],
                ),
                edge(
                    "edge:filed",
                    "org:whole-foods",
                    "source:sec",
                    "filed with",
                    &["evidence:related-party"],
                ),
            ],
        })),
    }
}

fn node(id: &str, component: &str, label: &str, subtitle: &str, x: f64, y: f64) -> TramNode {
    TramNode {
        tram_id: id.into(),
        world_id: "evidence".into(),
        label: label.into(),
        subtitle: subtitle.into(),
        x,
        y,
        components: vec![TramComponentSummary {
            component_id: component.into(),
            schema_version: 1,
            label: component.into(),
        }],
    }
}

fn edge(id: &str, source: &str, target: &str, relation: &str, evidence: &[&str]) -> TramEdge {
    TramEdge {
        id: id.into(),
        source_tram_id: source.into(),
        target_tram_id: target.into(),
        relation: relation.into(),
        evidence_ids: evidence.iter().map(|value| (*value).into()).collect(),
    }
}

pub fn document() -> ViewEnvelope {
    ViewEnvelope {
        id: "view:document:whole-foods-proxy".into(),
        kind: ViewKind::Document.into(),
        title: "2026 Proxy Statement".into(),
        subtitle: "Whole Foods Market · DEF 14A".into(),
        generated_at: now(),
        query_revision: "query:documents:4".into(),
        data: Some(Data::Document(DocumentView {
            document_id: "document:def14a:2026".into(),
            document_type: "DEF 14A".into(),
            filed_at: "2026-07-29".into(),
            source: "SEC EDGAR".into(),
            page_count: 86,
            anchors: vec![anchor("evidence:compensation", 42, "Executive compensation table"), anchor("evidence:related-party", 61, "Related-party transaction disclosure")],
            blocks: vec![
                DocumentBlock { id: "h1".into(), kind: DocumentBlockKind::Heading.into(), text: "Executive Compensation".into(), rows: vec![], highlights: vec![] },
                DocumentBlock {
                    id: "p1".into(), kind: DocumentBlockKind::Paragraph.into(),
                    text: "The compensation committee reviewed total compensation against operating performance and approved a special retention award.".into(),
                    rows: vec![],
                    highlights: vec![DocumentHighlight { phrase: "special retention award".into(), tone: HighlightTone::Risk.into(), evidence_id: "evidence:compensation".into() }],
                },
                DocumentBlock {
                    id: "t1".into(), kind: DocumentBlockKind::Table.into(), text: String::new(), highlights: vec![],
                    rows: vec![
                        DocumentRow { cells: vec!["Named executive officer".into(), "Salary".into(), "Stock awards".into(), "Total".into()] },
                        DocumentRow { cells: vec!["Mara Vale".into(), "$925,000".into(), "$4,800,000".into(), "$6,214,000".into()] },
                    ],
                },
            ],
        })),
    }
}

fn anchor(id: &str, page: u32, label: &str) -> EvidenceAnchor {
    EvidenceAnchor {
        id: id.into(),
        document_id: "document:def14a:2026".into(),
        page: Some(page),
        start_offset: None,
        end_offset: None,
        label: label.into(),
    }
}

pub fn xy() -> ViewEnvelope {
    ViewEnvelope {
        id: "view:xy:cash-conversion".into(),
        kind: ViewKind::Xy.into(),
        title: "Revenue vs. operating cash flow".into(),
        subtitle: "Whole Foods Market · quarterly · USD millions".into(),
        generated_at: now(),
        query_revision: "query:cash-conversion:2".into(),
        data: Some(Data::Xy(XyView {
            x_label: "Fiscal quarter".into(),
            y_label: "USD millions".into(),
            series: vec![
                series(
                    "revenue",
                    "Revenue",
                    &[412., 438., 461., 488., 523., 551., 589., 624.],
                ),
                series(
                    "cash",
                    "Operating cash flow",
                    &[76., 81., 79., 85., 72., 69., 64., 58.],
                ),
            ],
        })),
    }
}

fn series(id: &str, label: &str, values: &[f64]) -> XySeries {
    let quarters = [
        "Q1 25", "Q2 25", "Q3 25", "Q4 25", "Q1 26", "Q2 26", "Q3 26", "Q4 26",
    ];
    XySeries {
        id: id.into(),
        label: label.into(),
        unit: "USDm".into(),
        points: values
            .iter()
            .zip(quarters)
            .map(|(y, x)| XyPoint {
                x: x.into(),
                y: *y,
                evidence_id: String::new(),
            })
            .collect(),
    }
}

pub fn table() -> ViewEnvelope {
    ViewEnvelope {
        id: "view:table:material-facts".into(),
        kind: ViewKind::Table.into(),
        title: "Material facts".into(),
        subtitle: "Whole Foods Market · last 12 months".into(),
        generated_at: now(),
        query_revision: "query:material-facts:7".into(),
        data: Some(Data::Table(TableView {
            columns: vec![
                column("fact", "Fact", TableColumnKind::Text),
                column("value", "Value", TableColumnKind::Text),
                column("period", "Period", TableColumnKind::Date),
                column("source", "Source", TableColumnKind::Text),
                column("confidence", "Confidence", TableColumnKind::Confidence),
            ],
            rows: vec![
                fact_row(
                    "fact:1",
                    "Revenue",
                    "$624m",
                    "Q4 2026",
                    "10-Q",
                    0.99,
                    "evidence:1",
                ),
                fact_row(
                    "fact:2",
                    "Operating cash flow",
                    "$58m",
                    "Q4 2026",
                    "10-Q",
                    0.99,
                    "evidence:2",
                ),
                fact_row(
                    "fact:3",
                    "Executive compensation",
                    "$6.21m",
                    "FY 2026",
                    "DEF 14A",
                    0.97,
                    "evidence:compensation",
                ),
            ],
        })),
    }
}

fn column(key: &str, label: &str, kind: TableColumnKind) -> TableColumn {
    TableColumn {
        key: key.into(),
        label: label.into(),
        kind: kind.into(),
    }
}

fn fact_row(
    id: &str,
    fact: &str,
    value: &str,
    period: &str,
    source: &str,
    confidence: f64,
    evidence: &str,
) -> TableRow {
    let fields = [
        ("fact", string_value(fact)),
        ("value", string_value(value)),
        ("period", string_value(period)),
        ("source", string_value(source)),
        ("confidence", number_value(confidence)),
    ]
    .into_iter()
    .map(|(key, value)| (key.into(), value))
    .collect();
    TableRow {
        id: id.into(),
        values: fields,
        evidence_ids: vec![evidence.into()],
    }
}

fn string_value(value: &str) -> Value {
    Value {
        kind: Some(ValueKind::StringValue(value.into())),
    }
}
fn number_value(value: f64) -> Value {
    Value {
        kind: Some(ValueKind::NumberValue(value)),
    }
}

#[allow(dead_code)]
fn empty_struct() -> Struct {
    Struct {
        fields: Default::default(),
    }
}
