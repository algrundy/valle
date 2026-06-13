fn main() {
    println!("Hello, world!");
}
pub struct IndexedDocument {
    pub doc_id: String,
    pub object_key: String,
    pub offset: u64,
    pub length: u64,
    pub url: Option<String>,
    pub warc_date: Option<String>,
    pub content_type: Option<String>,
    pub text: String,
}