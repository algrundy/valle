//! Page-level full-text search over verified `document-text-v1` artifacts.
//!
//! One Tantivy document per extracted page. Every hit carries the workspace,
//! filing, artifact identity, page number and the artifact's own page locator
//! (`evidence_ref`), so a caller can open the exact page that matched.
//! Workspace and filing are exact-match filters, never free text: a query in
//! one workspace cannot see pages indexed in another.

use tantivy::{
    Index, IndexReader, IndexWriter, TantivyDocument, Term,
    collector::TopDocs,
    query::{BooleanQuery, Occur, Query, QueryParser, TermQuery},
    schema::{Field, IndexRecordOption, STORED, STRING, Schema, TEXT, Value},
    snippet::SnippetGenerator,
};

use prost::Message;

use crate::proto::{ExtractedDocument, TypedObjectReference};

const WRITER_HEAP_BYTES: usize = 50_000_000;

/// Who indexed this artifact. The filing ID comes from the caller's
/// provenance; the artifact itself does not carry one.
pub(crate) struct PageSource<'a> {
    pub workspace_id: &'a str,
    pub world_id: &'a str,
    pub execution_id: &'a str,
    pub filing_id: &'a str,
    pub balance: Option<&'a crate::proto::PageBalance>,
    pub document: &'a ExtractedDocument,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct PageHit {
    pub workspace_id: String,
    pub world_id: String,
    pub execution_id: String,
    pub filing_id: String,
    pub artifact_id: String,
    /// `<algorithm>:<hex>` of the verified artifact object, when the
    /// artifact reference supplied one.
    pub artifact_digest: Option<String>,
    pub page: u32,
    /// The artifact's page locator, exactly as extracted.
    pub evidence_ref: String,
    /// Code-point offsets of the page in the artifact's canonical text.
    pub start: u64,
    pub end: u64,
    /// Matched fragment with layout whitespace collapsed for display.
    pub snippet: String,
    #[serde(skip_serializing)]
    pub balance: Option<crate::proto::PageBalance>,
}

#[derive(Clone, Copy)]
struct Fields {
    key: Field,
    workspace_id: Field,
    world_id: Field,
    execution_id: Field,
    filing_id: Field,
    artifact_id: Field,
    artifact_digest: Field,
    artifact_ref: Field,
    page: Field,
    evidence_ref: Field,
    start: Field,
    end: Field,
    text: Field,
    balance: Field,
}

pub(crate) struct PageIndex {
    index: Index,
    reader: IndexReader,
    writer: IndexWriter,
    fields: Fields,
}

impl PageIndex {
    pub(crate) fn open(path: Option<&std::path::Path>) -> tantivy::Result<Self> {
        let mut schema = Schema::builder();
        let fields = Fields {
            key: schema.add_text_field("key", STRING),
            workspace_id: schema.add_text_field("workspace_id", STRING | STORED),
            world_id: schema.add_text_field("world_id", STRING | STORED),
            execution_id: schema.add_text_field("execution_id", STORED),
            filing_id: schema.add_text_field("filing_id", STRING | STORED),
            artifact_id: schema.add_text_field("artifact_id", STRING | STORED),
            artifact_digest: schema.add_text_field("artifact_digest", STORED),
            artifact_ref: schema.add_bytes_field("artifact_ref", STORED),
            page: schema.add_u64_field("page", STORED),
            evidence_ref: schema.add_text_field("evidence_ref", STORED),
            start: schema.add_u64_field("start", STORED),
            end: schema.add_u64_field("end", STORED),
            text: schema.add_text_field("text", TEXT | STORED),
            balance: schema.add_bytes_field("contribution_balance", STORED),
        };
        let schema = schema.build();
        let index = match path {
            Some(path) => {
                std::fs::create_dir_all(path)?;
                Index::open_or_create(tantivy::directory::MmapDirectory::open(path)?, schema)?
            }
            None => Index::create_in_ram(schema),
        };
        let reader = index.reader()?;
        let writer = index.writer(WRITER_HEAP_BYTES)?;
        Ok(Self {
            index,
            reader,
            writer,
            fields,
        })
    }

    /// Replaces every page previously indexed for this workspace, filing and
    /// artifact, then commits. Returns the number of pages indexed.
    pub(crate) fn index(&mut self, source: &PageSource<'_>) -> tantivy::Result<usize> {
        let f = self.fields;
        let document = source.document;
        let key = artifact_key(
            source.workspace_id,
            source.filing_id,
            &document.artifact_id,
            source.world_id,
        );
        let digest = document
            .artifact
            .as_ref()
            .and_then(artifact_digest)
            .unwrap_or_default();
        let key_query =
            TermQuery::new(Term::from_field_text(f.key, &key), IndexRecordOption::Basic);
        if self
            .reader
            .searcher()
            .search(&key_query, &tantivy::collector::Count)?
            == document.pages.len()
        {
            return Ok(document.pages.len());
        }
        self.writer.delete_term(Term::from_field_text(f.key, &key));
        for page in &document.pages {
            let mut doc = TantivyDocument::default();
            doc.add_text(f.key, &key);
            doc.add_text(f.workspace_id, source.workspace_id);
            doc.add_text(f.world_id, source.world_id);
            doc.add_text(f.execution_id, source.execution_id);
            doc.add_text(f.filing_id, source.filing_id);
            doc.add_text(f.artifact_id, &document.artifact_id);
            doc.add_text(f.artifact_digest, &digest);
            if let Some(reference) = &document.artifact {
                doc.add_bytes(f.artifact_ref, &reference.encode_to_vec());
            }
            doc.add_u64(f.page, u64::from(page.page));
            doc.add_text(f.evidence_ref, &page.evidence_ref);
            doc.add_u64(f.start, page.start);
            doc.add_u64(f.end, page.end);
            doc.add_text(f.text, &page.text);
            if let Some(balance) = source
                .balance
                .filter(|balance| balance.evidence_ref == page.evidence_ref)
            {
                doc.add_bytes(f.balance, &balance.encode_to_vec());
            }
            self.writer.add_document(doc)?;
        }
        self.writer.commit()?;
        self.reader.reload()?;
        Ok(document.pages.len())
    }

    /// Pages in `workspace_id` / `filing_id` matching every term of `query`.
    pub(crate) fn search(
        &self,
        workspace_id: &str,
        filing_id: &str,
        query: &str,
        world_id: Option<&str>,
        limit: usize,
    ) -> tantivy::Result<Vec<PageHit>> {
        let f = self.fields;
        let mut parser = QueryParser::for_index(&self.index, vec![f.text]);
        parser.set_conjunction_by_default();
        let text_query = parser.parse_query(query)?;
        let exact = |field, value: &str| -> Box<dyn Query> {
            Box::new(TermQuery::new(
                Term::from_field_text(field, value),
                IndexRecordOption::Basic,
            ))
        };
        let mut clauses = vec![
            (Occur::Must, text_query.box_clone()),
            (Occur::Must, exact(f.workspace_id, workspace_id)),
        ];
        if !filing_id.is_empty() {
            clauses.push((Occur::Must, exact(f.filing_id, filing_id)));
        }
        if let Some(world_id) = world_id {
            clauses.push((Occur::Must, exact(f.world_id, world_id)));
        }
        let scoped = BooleanQuery::new(clauses);
        let searcher = self.reader.searcher();
        let snippets = SnippetGenerator::create(&searcher, &*text_query, f.text)?;
        let mut snippets = snippets;
        snippets.set_max_num_chars(320);
        let top = searcher.search(&scoped, &TopDocs::with_limit(limit * 4).order_by_score())?;
        let hits: Vec<PageHit> = top
            .into_iter()
            .map(|(_, address)| {
                let doc: TantivyDocument = searcher.doc(address)?;
                let text = |field| {
                    doc.get_first(field)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned()
                };
                let number = |field| {
                    doc.get_first(field)
                        .and_then(|v| v.as_u64())
                        .unwrap_or_default()
                };
                let digest = text(f.artifact_digest);
                Ok(PageHit {
                    workspace_id: text(f.workspace_id),
                    world_id: text(f.world_id),
                    execution_id: text(f.execution_id),
                    filing_id: text(f.filing_id),
                    artifact_id: text(f.artifact_id),
                    artifact_digest: (!digest.is_empty()).then_some(digest),
                    page: number(f.page) as u32,
                    evidence_ref: text(f.evidence_ref),
                    start: number(f.start),
                    end: number(f.end),
                    balance: doc
                        .get_first(f.balance)
                        .and_then(|v| v.as_bytes())
                        .and_then(|bytes| crate::proto::PageBalance::decode(bytes).ok()),
                    snippet: collapse_whitespace(snippets.snippet_from_doc(&doc).fragment()),
                })
            })
            .collect::<tantivy::Result<_>>()?;
        let mut seen = std::collections::HashSet::new();
        Ok(hits
            .into_iter()
            .filter(|hit| seen.insert((hit.artifact_id.clone(), hit.page)))
            .take(limit)
            .collect())
    }
}

impl PageIndex {
    /// The verified artifact reference indexed under exactly this workspace,
    /// filing and artifact, if any.
    pub(crate) fn artifact_ref(
        &self,
        workspace_id: &str,
        filing_id: &str,
        artifact_id: &str,
    ) -> tantivy::Result<Option<TypedObjectReference>> {
        let searcher = self.reader.searcher();
        let exact = |field, value| {
            (
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(field, value),
                    IndexRecordOption::Basic,
                )) as Box<dyn Query>,
            )
        };
        let query = BooleanQuery::new(vec![
            exact(self.fields.workspace_id, workspace_id),
            exact(self.fields.filing_id, filing_id),
            exact(self.fields.artifact_id, artifact_id),
        ]);
        let Some((_, address)) = searcher
            .search(&query, &TopDocs::with_limit(1).order_by_score())?
            .pop()
        else {
            return Ok(None);
        };
        let doc: TantivyDocument = searcher.doc(address)?;
        Ok(doc
            .get_first(self.fields.artifact_ref)
            .and_then(|value| value.as_bytes())
            .and_then(|bytes| TypedObjectReference::decode(bytes).ok()))
    }
}

fn artifact_key(workspace_id: &str, filing_id: &str, artifact_id: &str, world_id: &str) -> String {
    format!("{workspace_id}\u{1f}{filing_id}\u{1f}{artifact_id}\u{1f}{world_id}")
}

fn artifact_digest(reference: &TypedObjectReference) -> Option<String> {
    let object = reference.object.as_ref()?;
    (!object.digest_hex.is_empty())
        .then(|| format!("{}:{}", object.digest_algorithm, object.digest_hex))
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ImmutableObjectReference;
    use crate::services::execution::extracted_document;

    const WORKSPACE: &str = "workspace-texas-proof";
    const EMPTY_WORKSPACE: &str = "workspace-empty";
    const FILINGS: [&str; 2] = ["101035303", "101040189"];
    const QUERY: &str = "contribution balance";

    /// Real Vextract artifacts, named `<filing_id>.text.json`. The directory is
    /// machine-specific, so it comes from the environment:
    /// `VALLE_PAGE_SEARCH_ARTIFACTS=<dir> cargo test -p vapi page_search -- --ignored`
    fn load(filing_id: &str) -> ExtractedDocument {
        let dir = std::env::var("VALLE_PAGE_SEARCH_ARTIFACTS").expect(
            "set VALLE_PAGE_SEARCH_ARTIFACTS to the directory of <filing>.text.json artifacts",
        );
        let bytes =
            std::fs::read(format!("{dir}/{filing_id}.text.json")).expect("artifact readable");
        let mut document = extracted_document(&bytes).expect("valid document-text-v1");
        // Stands in for the reference `read_verified` checked these bytes against.
        document.artifact = Some(TypedObjectReference {
            contract: "document-text-v1".into(),
            object: Some(ImmutableObjectReference {
                digest_algorithm: "blake3".into(),
                digest_hex: blake3::hash(&bytes).to_hex().to_string(),
                size_bytes: bytes.len() as u64,
                media_type: "application/json".into(),
                ..Default::default()
            }),
        });
        document
    }

    fn search_all(index: &PageIndex, workspace: &str) -> Vec<Vec<PageHit>> {
        FILINGS
            .iter()
            .map(|filing| index.search(workspace, filing, QUERY, None, 10).unwrap())
            .collect()
    }

    #[test]
    #[ignore = "needs real Vextract artifacts via VALLE_PAGE_SEARCH_ARTIFACTS"]
    fn real_texas_filings_hit_page_two_and_stay_scoped() {
        let documents: Vec<_> = FILINGS
            .iter()
            .map(|filing| (*filing, load(filing)))
            .collect();
        let mut index = PageIndex::open(None).unwrap();
        let mut indexed = 0;
        for (filing_id, document) in &documents {
            indexed += index
                .index(&PageSource {
                    workspace_id: WORKSPACE,
                    world_id: "texas-filing",
                    execution_id: "run",
                    filing_id,
                    document,
                    balance: None,
                })
                .unwrap();
        }
        assert_eq!(indexed, 9 + 18, "one entry per extracted page");

        let first = search_all(&index, WORKSPACE);
        for ((filing_id, document), hits) in documents.iter().zip(&first) {
            let hit = hits.iter().find(|hit| hit.page == 2).expect("page-2 hit");
            let page = &document.pages[1];
            assert_eq!(hit.workspace_id, WORKSPACE);
            assert_eq!(hit.filing_id, *filing_id);
            assert_eq!(hit.artifact_id, document.artifact_id);
            assert_eq!(hit.evidence_ref, page.evidence_ref);
            assert_eq!((hit.start, hit.end), (page.start, page.end));
            let reference = document.artifact.as_ref().unwrap().object.as_ref().unwrap();
            assert_eq!(
                hit.artifact_digest.as_deref(),
                Some(&*format!("blake3:{}", reference.digest_hex))
            );
            let snippet = hit.snippet.to_lowercase();
            assert!(
                snippet.contains("contribution") && snippet.contains("balance"),
                "{}",
                hit.snippet
            );
            assert!(
                hits.iter().all(|hit| hit.filing_id == *filing_id),
                "no cross-filing hits"
            );
        }
        println!(
            "observed hits: {}",
            serde_json::to_string_pretty(&first).unwrap()
        );

        // The stacked "CONTRIBUTION / BALANCE" form label is not adjacent in
        // reading order, so a strict phrase query finds nothing.
        for filing_id in FILINGS {
            assert!(
                index
                    .search(WORKSPACE, filing_id, "\"contribution balance\"", None, 10)
                    .unwrap()
                    .is_empty()
            );
        }

        for (filing_id, document) in &documents {
            index
                .index(&PageSource {
                    workspace_id: WORKSPACE,
                    world_id: "texas-filing",
                    execution_id: "run",
                    filing_id,
                    document,
                    balance: None,
                })
                .unwrap();
        }
        assert_eq!(
            index.reader.searcher().num_docs(),
            9 + 18,
            "reindex replaces, never duplicates"
        );
        assert_eq!(
            search_all(&index, WORKSPACE),
            first,
            "reindex keeps hit identities and counts"
        );

        assert!(
            search_all(&index, EMPTY_WORKSPACE)
                .iter()
                .all(Vec::is_empty)
        );
    }
}
