use tantivy::schema::*;

#[derive(Clone)]
pub struct ClerkSchema {
    pub schema: Schema,
    pub doc_id: Field,
    pub doc_type: Field,
    pub title: Field,
    pub body: Field,
    pub source_id: Field,
    pub artifact_id: Field,
    pub entity_id: Field,
    pub fact_id: Field,
    pub ch_table: Field,
    pub ch_key: Field,
    pub evidence_ref: Field,
}

pub fn build_schema() -> ClerkSchema {
    let mut builder = Schema::builder();

    let doc_id = builder.add_text_field("doc_id", STRING | STORED);
    let doc_type = builder.add_text_field("doc_type", STRING | STORED);
    let title = builder.add_text_field("title", TEXT | STORED);
    let body = builder.add_text_field("body", TEXT | STORED);

    // Search result pointers. Tantivy finds candidates; ClickHouse remains truth.
    let source_id = builder.add_text_field("source_id", STRING | STORED);
    let artifact_id = builder.add_text_field("artifact_id", STRING | STORED);
    let entity_id = builder.add_text_field("entity_id", STRING | STORED);
    let fact_id = builder.add_text_field("fact_id", STRING | STORED);
    let ch_table = builder.add_text_field("ch_table", STRING | STORED);
    let ch_key = builder.add_text_field("ch_key", STRING | STORED);
    let evidence_ref = builder.add_text_field("evidence_ref", STRING | STORED);

    ClerkSchema {
        schema: builder.build(),
        doc_id,
        doc_type,
        title,
        body,
        source_id,
        artifact_id,
        entity_id,
        fact_id,
        ch_table,
        ch_key,
        evidence_ref,
    }
}
