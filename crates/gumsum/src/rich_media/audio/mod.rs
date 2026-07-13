use anyhow::Result;

use crate::rich_media::{
    content_type_is, metadata,
    traits::{ExtractionSink, MediaInput, RichMediaExtractor},
};

#[derive(Debug, Default)]
pub struct AudioExtractor;

impl RichMediaExtractor for AudioExtractor {
    fn name(&self) -> &'static str {
        "audio_extractor_v1"
    }

    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool {
        content_type_is(content_type, "audio/")
            || bytes.starts_with(b"ID3")
            || bytes.starts_with(b"fLaC")
            || bytes.starts_with(b"OggS")
            || bytes.starts_with(b"RIFF")
    }

    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
        sink.metadata(metadata(
            &input,
            "audio",
            "byte_length",
            input.bytes.len().to_string(),
        ))?;

        if let Some(kind) = sniff_audio_kind(input.bytes) {
            sink.metadata(metadata(&input, "audio", "container_hint", kind))?;
        }

        // V1 intentionally keeps this extractor conservative.
        // Rich tag/codec extraction can be added behind this same trait with lofty/symphonia.
        Ok(())
    }
}

fn sniff_audio_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"ID3") {
        return Some("mp3_id3");
    }

    if bytes.len() > 2 && bytes[0] == 0xff && (bytes[1] & 0xe0) == 0xe0 {
        return Some("mp3_frame");
    }

    if bytes.starts_with(b"fLaC") {
        return Some("flac");
    }

    if bytes.starts_with(b"OggS") {
        return Some("ogg");
    }

    if bytes.starts_with(b"RIFF") {
        return Some("riff");
    }

    None
}
