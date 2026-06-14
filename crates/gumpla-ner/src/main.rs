use anyhow::{Context, Result};
use chrono::Utc;
use gumpla_ner::{rule_only_engine, ExtractionConfig, ExtractionInput, TextSegment};
use std::{env, fs};

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let text_path = args
        .next()
        .context("usage: gumpla-ner <text-file> [config-json]")?;
    let config_path = args.next();

    let text = fs::read_to_string(&text_path)
        .with_context(|| format!("read input text file: {text_path}"))?;

    let config: ExtractionConfig = match config_path {
        Some(path) => {
            let raw = fs::read_to_string(&path).with_context(|| format!("read config: {path}"))?;
            serde_json::from_str(&raw).with_context(|| format!("parse config json: {path}"))?
        }
        None => default_dev_config(),
    };

    let input = ExtractionInput {
        artifact_id: "artifact:dev".to_string(),
        document_id: format!("document:dev:{text_path}"),
        source_id: Some("dev".to_string()),
        observed_at: Utc::now(),
        segments: vec![TextSegment {
            segment_id: "segment:0".to_string(),
            text,
            evidence_ref: "file:0".to_string(),
            properties_json: serde_json::json!({ "path": text_path }),
        }],
    };

    let engine = rule_only_engine(config)?;
    let rows = engine.extract(input).await?;

    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}

fn default_dev_config() -> ExtractionConfig {
    serde_json::from_value(serde_json::json!({
        "entity_rules": [
            {
                "entity_type": "organization",
                "extractor": "regex_org_suffix_v1",
                "pattern": "\\b[A-Z][A-Za-z0-9&.,' -]+\\s+(Inc\\.|LLC|Corp\\.|Corporation|Committee|Agency|Department)\\b",
                "confidence": 0.55
            }
        ],
        "keyword_rules": [
            { "keyword": "criticized", "keyword_type": "stance_term", "score": 0.80 },
            { "keyword": "accused", "keyword_type": "stance_term", "score": 0.85 },
            { "keyword": "praised", "keyword_type": "stance_term", "score": 0.75 },
            { "keyword": "warned", "keyword_type": "risk_term", "score": 0.70 }
        ],
        "stance_rules": [
            { "term": "criticized", "polarity": "critical", "score": 0.80 },
            { "term": "accused", "polarity": "critical", "score": 0.85 },
            { "term": "praised", "polarity": "supportive", "score": 0.75 },
            { "term": "warned", "polarity": "risk", "score": 0.70 }
        ]
    }))
    .expect("default dev extraction config must deserialize")
}
