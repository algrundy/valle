use std::io::Cursor;

use anyhow::Result;
use image::GenericImageView;

use crate::rich_media::{
    content_type_is, metadata,
    traits::{ExtractionSink, MediaInput, RichMediaExtractor},
};

#[derive(Debug, Default)]
pub struct ImageExtractor;

impl RichMediaExtractor for ImageExtractor {
    fn name(&self) -> &'static str {
        "image_extractor_v1"
    }

    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool {
        content_type_is(content_type, "image/")
            || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes.starts_with(b"\xff\xd8\xff")
            || bytes.starts_with(b"GIF87a")
            || bytes.starts_with(b"GIF89a")
            || bytes.starts_with(b"RIFF")
    }

    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
        sink.metadata(metadata(
            &input,
            "image",
            "byte_length",
            input.bytes.len().to_string(),
        ))?;

        if let Ok(format) = image::guess_format(input.bytes) {
            sink.metadata(metadata(&input, "image", "format", format!("{format:?}")))?;
        }

        let image = image::load_from_memory(input.bytes)?;
        let (width, height) = image.dimensions();

        sink.metadata(metadata(&input, "image", "width", width.to_string()))?;
        sink.metadata(metadata(&input, "image", "height", height.to_string()))?;

        extract_exif(input, sink)?;

        Ok(())
    }
}

fn extract_exif(input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
    let mut cursor = Cursor::new(input.bytes);

    let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) else {
        return Ok(());
    };

    for field in exif.fields() {
        let key = format!("exif.{:?}", field.tag);
        let value = field.display_value().with_unit(&exif).to_string();

        if !value.is_empty() {
            sink.metadata(metadata(&input, "image", key, value))?;
        }
    }

    Ok(())
}
