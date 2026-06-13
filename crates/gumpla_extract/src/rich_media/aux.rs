use crate::rich_media::{MediaInput, MediaMetadata};

pub fn stable_doc_id(prefix: &str, source_doc_id: &str, suffix: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    hasher.update(b":");
    hasher.update(source_doc_id.as_bytes());
    hasher.update(b":");
    hasher.update(suffix.as_bytes());

    format!("{}_{}", prefix, hex::encode(hasher.finalize()))
}

pub fn content_type_is(content_type: Option<&str>, expected_prefix: &str) -> bool {
    content_type
        .map(|ct| ct.to_ascii_lowercase().starts_with(expected_prefix))
        .unwrap_or(false)
}

pub fn metadata(
    input: &MediaInput<'_>,
    media_type: impl Into<String>,
    key: impl Into<String>,
    value: impl Into<String>,
) -> MediaMetadata {
    MediaMetadata {
        source_doc_id: input.source_doc_id.to_string(),
        url: input.url.map(ToOwned::to_owned),
        media_type: media_type.into(),
        key: key.into(),
        value: value.into(),
    }
}
