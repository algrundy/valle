use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use tantivy::{TantivyDocument, collector::TopDocs, query::QueryParser, schema::Value};

use crate::indexes::{INDEX_DOCS, INDEX_ENTITIES, INDEX_FACTS, MultiIndex};

#[derive(Debug, Clone, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default)]
    pub indexes: Vec<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub hydrate_facts: bool,
}

fn default_limit() -> usize {
    25
}

#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub score: f32,
    pub index: String,
    pub doc_id: String,
    pub doc_type: String,
    pub title: String,
    pub source_id: String,
    pub artifact_id: String,
    pub entity_id: String,
    pub fact_id: String,
    pub ch_table: String,
    pub ch_key: String,
    pub evidence_ref: String,
    /// V1: hydrated associated facts can live here once the facts query is finalized.
    /// For now the hit carries enough ClickHouse pointers to hydrate without another search call.
    pub associated_facts: Vec<serde_json::Value>,
}

pub async fn search(indexes: &MultiIndex, req: SearchRequest) -> Result<SearchResponse> {
    let wanted = if req.indexes.is_empty() {
        vec![
            INDEX_ENTITIES.to_string(),
            INDEX_FACTS.to_string(),
            INDEX_DOCS.to_string(),
        ]
    } else {
        req.indexes.clone()
    };

    let mut hits = Vec::new();

    for name in wanted {
        let managed = indexes
            .named(&name)
            .ok_or_else(|| anyhow!("unknown index `{}`", name))?;

        let reader = managed.index.reader()?;
        let searcher = reader.searcher();
        let schema = &indexes.schema;
        let parser = QueryParser::for_index(&managed.index, vec![schema.title, schema.body]);
        let query = parser.parse_query(&req.query)?;
        let top_docs = searcher.search(&query, &TopDocs::with_limit(req.limit))?;

        for (score, addr) in top_docs {
            let doc: TantivyDocument = searcher.doc(addr)?;
            hits.push(SearchHit {
                score,
                index: name.clone(),
                doc_id: get_text(&doc, schema.doc_id),
                doc_type: get_text(&doc, schema.doc_type),
                title: get_text(&doc, schema.title),
                source_id: get_text(&doc, schema.source_id),
                artifact_id: get_text(&doc, schema.artifact_id),
                entity_id: get_text(&doc, schema.entity_id),
                fact_id: get_text(&doc, schema.fact_id),
                ch_table: get_text(&doc, schema.ch_table),
                ch_key: get_text(&doc, schema.ch_key),
                evidence_ref: get_text(&doc, schema.evidence_ref),
                associated_facts: Vec::new(),
            });
        }
    }

    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(req.limit);

    // Next concrete step:
    // if req.hydrate_facts { hydrate_associated_facts(indexes, &mut hits).await?; }
    // That should query ClickHouse by entity_id/fact_id/ch_key and attach compact fact rows.

    Ok(SearchResponse {
        query: req.query,
        hits,
    })
}

fn get_text(doc: &TantivyDocument, field: tantivy::schema::Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}
