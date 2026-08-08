use std::io::Cursor;

use extractlib::{
    ArtifactReader, ComponentRef, ExtractCommand, ExtractConfig, ExtractInput, ExtractTaskEvent,
    ExtractionContext, ExtractionEvent, ExtractionPlan, InMemoryArtifact, VecEventSink,
    default_component_registry, execute_decoder, extract_once,
    rich_media::{
        MediaInput, RichMediaExtractor, VecExtractionSink,
        audio::AudioExtractor,
        image::ImageExtractor,
        pdf::{PdfMetaExtractor, PdfOcrExtractor, PdfTextExtractor},
    },
    run_extract_task,
    web::{
        html::{
            SelectorMode, SelectorRule, extract_selectors_from_html, extract_title,
            extract_visibleish_text,
        },
        regex_extract::{RegexRule, extract_regex},
        resources::{RelationshipType, ResourceExtractionOptions, ResourceType, extract_resources},
    },
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use std::collections::HashMap;

#[test]
fn html_helpers_extract_title_visible_text_and_selector_modes() {
    let source = r#"
        <html>
          <head><title>  Annual Report  </title></head>
          <body>
            <h1>Revenue</h1>
            <p class="amount" data-unit="USD">  624 million </p>
            <p class="amount">58 million</p>
          </body>
        </html>
    "#;

    assert_eq!(extract_title(source).as_deref(), Some("Annual Report"));
    assert_eq!(
        extract_visibleish_text(source),
        "Revenue 624 million 58 million"
    );

    let results = extract_selectors_from_html(
        source,
        &[
            SelectorRule {
                name: "amounts".into(),
                selector: ".amount".into(),
                mode: SelectorMode::Text,
                attribute: None,
                multiple: true,
            },
            SelectorRule {
                name: "unit".into(),
                selector: ".amount".into(),
                mode: SelectorMode::Attr,
                attribute: Some("data-unit".into()),
                multiple: false,
            },
            SelectorRule {
                name: "body_html".into(),
                selector: "body".into(),
                mode: SelectorMode::Html,
                attribute: None,
                multiple: false,
            },
        ],
    )
    .expect("valid selectors");

    assert_eq!(results[0].values, ["624 million", "58 million"]);
    assert_eq!(results[1].values, ["USD"]);
    assert!(results[2].values[0].contains("<h1>Revenue</h1>"));
}

#[test]
fn selector_errors_are_explicit() {
    let bad_selector = SelectorRule {
        name: "bad".into(),
        selector: "[".into(),
        mode: SelectorMode::Text,
        attribute: None,
        multiple: false,
    };
    assert!(extract_selectors_from_html("<html/>", &[bad_selector]).is_err());

    let missing_attribute = SelectorRule {
        name: "missing".into(),
        selector: "p".into(),
        mode: SelectorMode::Attr,
        attribute: None,
        multiple: false,
    };
    assert!(extract_selectors_from_html("<p>value</p>", &[missing_attribute]).is_err());
}

#[test]
fn regex_rules_support_named_and_indexed_captures() {
    let rules = [RegexRule {
        name: "measurements".into(),
        pattern: r"(?P<label>Revenue|Cash):\s*\$(\d+)".into(),
        fields: HashMap::from([
            ("name".into(), "label".into()),
            ("amount".into(), "2".into()),
            ("missing".into(), "unknown".into()),
        ]),
    }];

    let output = extract_regex("Revenue: $624; Cash: $58", &rules).expect("regex extraction");
    assert_eq!(output[0].records.len(), 2);
    assert_eq!(output[0].records[0]["name"], "Revenue");
    assert_eq!(output[0].records[0]["amount"], "624");
    assert_eq!(output[0].records[0]["missing"], "");
}

#[test]
fn resource_discovery_resolves_deduplicates_and_filters_origins() {
    let source = r#"
      <link rel="stylesheet" href="/app.css#version">
      <link rel="stylesheet" href="/app.css">
      <script src="https://cdn.example.test/app.js"></script>
      <img src="images/chart.png">
      <img srcset="images/chart.png 1x, images/chart@2x.png 2x">
      <iframe src="/details"></iframe>
    "#;

    let same_origin = extract_resources(
        "https://filings.example.test/reports/annual.html",
        source,
        ResourceExtractionOptions {
            max_resources: 20,
            include_cross_origin: false,
            include_iframes: true,
        },
    )
    .expect("resource extraction");

    assert_eq!(same_origin.len(), 4);
    assert!(
        same_origin
            .iter()
            .all(|resource| !resource.normalized_url.contains('#'))
    );
    assert!(same_origin.iter().any(|resource| {
        matches!(resource.resource_type, ResourceType::Iframe)
            && matches!(resource.relationship_type, RelationshipType::Iframe)
    }));
    assert!(
        !same_origin
            .iter()
            .any(|resource| resource.normalized_url.contains("cdn.example"))
    );

    let limited = extract_resources(
        "https://filings.example.test/report",
        source,
        ResourceExtractionOptions {
            max_resources: 2,
            include_cross_origin: true,
            include_iframes: true,
        },
    )
    .expect("limited extraction");
    assert_eq!(limited.len(), 2);
}

#[test]
fn audio_extractor_emits_conservative_container_metadata() {
    let extractor = AudioExtractor;
    let bytes = b"ID3\x04\x00\x00mock";
    let input = MediaInput {
        url: Some("https://example.test/call.mp3"),
        content_type: Some("audio/mpeg"),
        bytes,
        source_doc_id: "call:1",
    };
    let mut sink = VecExtractionSink::new();

    assert!(extractor.supports(input.content_type, input.bytes));
    extractor.extract(input, &mut sink).expect("audio metadata");

    assert!(sink.metadata.iter().any(|item| item.key == "byte_length"));
    assert!(
        sink.metadata
            .iter()
            .any(|item| { item.key == "container_hint" && item.value == "mp3_id3" })
    );
    assert!(sink.documents.is_empty());
    assert!(sink.facts.is_empty());
}

#[test]
fn image_extractor_emits_format_and_dimensions() {
    let image = RgbImage::from_pixel(3, 2, Rgb([60, 20, 90]));
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut encoded, ImageFormat::Png)
        .expect("encode fixture");
    let bytes = encoded.into_inner();
    let input = MediaInput {
        url: None,
        content_type: Some("image/png"),
        bytes: &bytes,
        source_doc_id: "image:1",
    };
    let mut sink = VecExtractionSink::new();

    ImageExtractor
        .extract(input, &mut sink)
        .expect("image metadata");

    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "width" && item.value == "3")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "height" && item.value == "2")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "format" && item.value == "Png")
    );
}

#[test]
fn pdf_metadata_and_ocr_routing_do_not_require_valid_page_content() {
    let bytes = b"%PDF-1.7\nplaceholder";
    let input = MediaInput {
        url: None,
        content_type: Some("application/pdf"),
        bytes,
        source_doc_id: "pdf:1",
    };
    let mut sink = VecExtractionSink::new();

    PdfMetaExtractor
        .extract(input.clone(), &mut sink)
        .expect("PDF metadata");
    PdfOcrExtractor { max_pages: Some(7) }
        .extract(input, &mut sink)
        .expect("OCR routing metadata");

    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "version" && item.value == "1.7")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "ocr_candidate" && item.value == "true")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "ocr_max_pages" && item.value == "7")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| item.key == "ocr_status" && item.value == "scheduled")
    );
}

#[test]
fn pdf_text_extractor_emits_searchable_embedded_text() {
    let bytes = pdf_with_text("Revenue was 624 million USD");
    let input = MediaInput {
        url: Some("https://example.test/annual.pdf"),
        content_type: Some("application/pdf"),
        bytes: &bytes,
        source_doc_id: "pdf:text",
    };
    let mut sink = VecExtractionSink::new();

    PdfTextExtractor
        .extract(input, &mut sink)
        .expect("embedded PDF text");

    assert_eq!(sink.documents.len(), 1);
    assert!(
        sink.documents[0]
            .text
            .contains("Revenue was 624 million USD")
    );
    assert!(
        sink.metadata
            .iter()
            .any(|item| { item.key == "embedded_text" && item.value == "true" })
    );
    assert!(sink.metadata.iter().any(|item| item.key == "text_length"));
}

fn pdf_with_text(text: &str) -> Vec<u8> {
    use lopdf::{
        Document, Object, Stream,
        content::{Content, Operation},
        dictionary,
    };

    let mut document = Document::with_version("1.5");
    let pages_id = document.new_object_id();
    let font_id = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Courier",
    });
    let resources_id = document.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new("Td", vec![50.into(), 750.into()]),
            Operation::new("Tj", vec![Object::string_literal(text)]),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = document.add_object(Stream::new(
        dictionary! {},
        content.encode().expect("encode PDF content"),
    ));
    let page_id = document.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
    });
    document.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }),
    );
    let catalog_id = document.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    document.trailer.set("Root", catalog_id);

    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("serialize PDF fixture");
    bytes
}

#[test]
fn extract_once_handles_html_and_unknown_binary_inputs() {
    let html = extract_once(
        &ExtractConfig::default(),
        ExtractInput {
            source_doc_id: "html:1".into(),
            url: Some("https://example.test/report".into()),
            content_type: Some("text/html".into()),
            bytes: b"<html><head><title>Report</title></head><body>Revenue 624</body></html>"
                .to_vec(),
        },
    )
    .expect("HTML extraction");
    assert_eq!(html.documents.len(), 1);
    assert_eq!(html.documents[0].title.as_deref(), Some("Report"));
    assert_eq!(html.documents[0].text, "Revenue 624");

    let unknown = extract_once(
        &ExtractConfig::default(),
        ExtractInput {
            source_doc_id: "binary:1".into(),
            url: None,
            content_type: Some("application/octet-stream".into()),
            bytes: vec![0, 1, 2, 3],
        },
    )
    .expect("unknown metadata");
    assert!(unknown.documents.is_empty());
    assert!(
        unknown
            .metadata
            .iter()
            .any(|item| item.key == "byte_length" && item.value == "4")
    );
}

#[tokio::test]
async fn task_loop_emits_success_failure_and_shutdown_events() {
    let (command_tx, command_rx) = tokio::sync::mpsc::channel(4);
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
    let task = tokio::spawn(run_extract_task(
        ExtractConfig::default(),
        command_rx,
        event_tx,
    ));

    command_tx
        .send(ExtractCommand::Extract(ExtractInput {
            source_doc_id: "valid:1".into(),
            url: None,
            content_type: Some("text/html".into()),
            bytes: b"<html><body>valid</body></html>".to_vec(),
        }))
        .await
        .expect("send valid input");
    command_tx
        .send(ExtractCommand::Extract(ExtractInput {
            source_doc_id: "invalid:1".into(),
            url: None,
            content_type: Some("text/html".into()),
            bytes: vec![0xff, 0xfe],
        }))
        .await
        .expect("send invalid input");
    command_tx
        .send(ExtractCommand::Shutdown)
        .await
        .expect("shutdown");

    assert!(matches!(
        event_rx.recv().await,
        Some(ExtractTaskEvent::Extracted(_))
    ));
    assert!(matches!(
        event_rx.recv().await,
        Some(ExtractTaskEvent::Failed { source_doc_id, .. }) if source_doc_id == "invalid:1"
    ));
    task.await.expect("task join").expect("task success");
}

#[test]
fn artifact_materialization_enforces_component_limits() {
    let mut artifact = InMemoryArtifact::new(
        "artifact:large",
        "source:large",
        None,
        Some("application/octet-stream".into()),
        vec![0; 32],
    );

    assert!(artifact.materialize(31).is_err());
    assert_eq!(artifact.materialize(32).expect("exact limit").len(), 32);
}

#[test]
fn registry_exposes_existing_component_descriptors() {
    let registry = default_component_registry().expect("registry");
    let descriptors = registry.decoder_descriptors();

    assert!(
        descriptors
            .iter()
            .any(|item| item.id == "document.html.visible_text")
    );
    assert!(
        descriptors
            .iter()
            .any(|item| item.id == "legacy.pdf_text_v1")
    );
    assert!(
        descriptors
            .iter()
            .any(|item| item.id == "legacy.image_extractor_v1")
    );
    assert!(
        descriptors
            .iter()
            .any(|item| item.id == "legacy.audio_extractor_v1")
    );
    assert!(descriptors.iter().all(|item| item.revision > 0));
}

#[test]
fn legacy_decoder_runs_through_revision_pinned_plan() {
    let registry = default_component_registry().expect("registry");
    let mut artifact = InMemoryArtifact::new(
        "artifact:audio",
        "source:audio",
        None,
        Some("audio/mpeg".into()),
        b"ID3\x04\x00\x00mock".to_vec(),
    );
    let plan = ExtractionPlan {
        plan_id: "plan:audio".into(),
        decoder: ComponentRef {
            id: "legacy.audio_extractor_v1".into(),
            revision: 1,
        },
        analyzers: vec![],
    };
    let context = ExtractionContext {
        execution_id: "execution:audio".into(),
        tenant_scope: None,
        deadline_unix_ms: None,
    };
    let mut sink = VecEventSink::default();

    let report = execute_decoder(&registry, &plan, &context, &mut artifact, &mut sink)
        .expect("legacy adapter");
    assert!(report.complete);
    assert!(sink.events.iter().any(|event| matches!(event, ExtractionEvent::Metadata { metadata } if metadata.key == "container_hint")));
}
