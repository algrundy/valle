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

pub type Error = tantivy::TantivyError;
pub type Result<T> = tantivy::Result<T>;

const WRITER_HEAP_BYTES: usize = 50_000_000;

/// Scope and reference for the verified extraction being indexed.
pub struct PageSource<'a> {
    pub workspace_id: &'a str,
    pub world_id: &'a str,
    pub execution_id: &'a str,
    pub filing_id: &'a str,
    pub artifact_id: &'a str,
    pub artifact_digest: Option<&'a str>,
    /// Opaque reference encoded by the caller. Search only stores it for lookup.
    pub artifact_ref: Option<&'a [u8]>,
}

pub struct Page<'a> {
    pub number: u32,
    pub start: u64,
    pub end: u64,
    pub evidence_ref: &'a str,
    pub text: &'a str,
    /// Optional result metadata interpreted by the caller.
    pub metadata: Option<&'a [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageHit {
    pub workspace_id: String,
    pub world_id: String,
    pub execution_id: String,
    pub filing_id: String,
    pub artifact_id: String,
    pub artifact_digest: Option<String>,
    pub page: u32,
    /// The artifact's page locator, exactly as extracted.
    pub evidence_ref: String,
    /// Code-point offsets of the page in the artifact's canonical text.
    pub start: u64,
    pub end: u64,
    /// Matched fragment with layout whitespace collapsed for display.
    pub snippet: String,
    pub metadata: Option<Vec<u8>>,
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
    metadata: Field,
}

pub struct PageIndex {
    index: Index,
    reader: IndexReader,
    writer: IndexWriter,
    fields: Fields,
}

impl PageIndex {
    pub fn open(path: Option<&std::path::Path>) -> Result<Self> {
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
            // Keep the existing field name so indexes written by Vapi reopen in place.
            metadata: schema.add_bytes_field("contribution_balance", STORED),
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

    /// Indexes an immutable extraction. Replaying the same workspace, world,
    /// filing and artifact returns the existing page count without writing again.
    pub fn index<'a>(
        &mut self,
        source: &PageSource<'_>,
        pages: impl ExactSizeIterator<Item = Page<'a>>,
    ) -> Result<usize> {
        let f = self.fields;
        let page_count = pages.len();
        let key = artifact_key(
            source.workspace_id,
            source.filing_id,
            source.artifact_id,
            source.world_id,
        );
        let term = Term::from_field_text(f.key, &key);
        let key_query = TermQuery::new(term.clone(), IndexRecordOption::Basic);
        if self
            .reader
            .searcher()
            .search(&key_query, &tantivy::collector::Count)?
            == page_count
        {
            return Ok(page_count);
        }

        self.writer.delete_term(term);
        for page in pages {
            let mut doc = TantivyDocument::default();
            doc.add_text(f.key, &key);
            doc.add_text(f.workspace_id, source.workspace_id);
            doc.add_text(f.world_id, source.world_id);
            doc.add_text(f.execution_id, source.execution_id);
            doc.add_text(f.filing_id, source.filing_id);
            doc.add_text(f.artifact_id, source.artifact_id);
            doc.add_text(
                f.artifact_digest,
                source.artifact_digest.unwrap_or_default(),
            );
            if let Some(reference) = source.artifact_ref {
                doc.add_bytes(f.artifact_ref, reference);
            }
            doc.add_u64(f.page, u64::from(page.number));
            doc.add_text(f.evidence_ref, page.evidence_ref);
            doc.add_u64(f.start, page.start);
            doc.add_u64(f.end, page.end);
            doc.add_text(f.text, page.text);
            if let Some(metadata) = page.metadata {
                doc.add_bytes(f.metadata, metadata);
            }
            self.writer.add_document(doc)?;
        }
        self.writer.commit()?;
        self.reader.reload()?;
        Ok(page_count)
    }

    /// Pages in `workspace_id` / `filing_id` matching every term of `query`.
    pub fn search(
        &self,
        workspace_id: &str,
        filing_id: &str,
        query: &str,
        world_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<PageHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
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
        let mut snippets = SnippetGenerator::create(&searcher, &*text_query, f.text)?;
        snippets.set_max_num_chars(320);
        let top = searcher.search(
            &scoped,
            &TopDocs::with_limit(limit.saturating_mul(4)).order_by_score(),
        )?;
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
                    metadata: doc
                        .get_first(f.metadata)
                        .and_then(|v| v.as_bytes())
                        .map(<[u8]>::to_vec),
                    snippet: collapse_whitespace(snippets.snippet_from_doc(&doc).fragment()),
                })
            })
            .collect::<Result<_>>()?;
        let mut seen = std::collections::HashSet::new();
        Ok(hits
            .into_iter()
            .filter(|hit| seen.insert((hit.artifact_id.clone(), hit.page)))
            .take(limit)
            .collect())
    }

    /// The verified artifact reference indexed under exactly this workspace,
    /// filing and artifact, if any.
    pub fn artifact_ref(
        &self,
        workspace_id: &str,
        filing_id: &str,
        artifact_id: &str,
    ) -> Result<Option<Vec<u8>>> {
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
            .map(<[u8]>::to_vec))
    }
}

fn artifact_key(workspace_id: &str, filing_id: &str, artifact_id: &str, world_id: &str) -> String {
    format!("{workspace_id}\u{1f}{filing_id}\u{1f}{artifact_id}\u{1f}{world_id}")
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_reopen_without_duplicates_and_keep_their_scoped_references() {
        let dir = std::env::temp_dir().join(format!("vsearch-test-{}", uuid::Uuid::new_v4()));
        let source = PageSource {
            workspace_id: "investigation",
            world_id: "texas",
            execution_id: "exec-1",
            filing_id: "101040189",
            artifact_id: "artifact-1",
            artifact_digest: Some("blake3:123"),
            artifact_ref: Some(b"encoded artifact"),
        };
        let pages = || {
            [Page {
                number: 2,
                start: 42,
                end: 62,
                evidence_ref: "pdf:sha256:123#page=2",
                text: "contribution balance",
                metadata: Some(b"encoded metadata"),
            }]
            .into_iter()
        };
        {
            let mut index = PageIndex::open(Some(&dir)).unwrap();
            assert_eq!(index.index(&source, pages()).unwrap(), 1);
            assert_eq!(index.index(&source, pages()).unwrap(), 1);
            assert_eq!(index.reader.searcher().num_docs(), 1);
        }

        let index = PageIndex::open(Some(&dir)).unwrap();
        let hits = index
            .search(
                "investigation",
                "101040189",
                "contribution balance",
                Some("texas"),
                10,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!((hit.page, hit.start, hit.end), (2, 42, 62));
        assert_eq!(hit.evidence_ref, "pdf:sha256:123#page=2");
        assert_eq!(hit.metadata.as_deref(), Some(&b"encoded metadata"[..]));
        assert_eq!(
            index
                .artifact_ref(&hit.workspace_id, &hit.filing_id, &hit.artifact_id)
                .unwrap()
                .as_deref(),
            source.artifact_ref,
        );
        for (space, filing, world) in [
            ("empty", "101040189", Some("texas")),
            ("investigation", "101035303", Some("texas")),
            ("investigation", "101040189", Some("other-world")),
        ] {
            assert!(
                index
                    .search(space, filing, "contribution balance", world, 10)
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(
            index
                .artifact_ref("empty", "101040189", "artifact-1")
                .unwrap(),
            None
        );
        drop(index);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
