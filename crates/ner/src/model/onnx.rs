//! ONNX token-classification NER backend.
//!
//! Runtime ownership stays here:
//! - `tokenizers` loads `tokenizer.json`
//! - `serde_json` loads `config.json` / `id2label`
//! - `ort` loads and runs `model.onnx`
//!
//! The rest of Gumpla only sees `NerBackend -> Vec<NerMention>`.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tokenizers::{EncodeInput, Tokenizer};
use tokio::sync::Mutex;

use crate::types::{NerBackend, NerMention, TextSegment, normalize_surface};

#[derive(Debug, Clone)]
pub struct OnnxNerConfig {
    pub model_dir: PathBuf,
    pub max_length: usize,
    pub score_threshold: f32,
}

pub struct OnnxNerBackend {
    config: OnnxNerConfig,
    tokenizer: Tokenizer,
    labels: LabelSet,
    // ORT sessions are mutable for `run`, so put the session behind an async mutex.
    // This is simple and safe for the v1 daemon. Batching/pools can come later.
    session: Arc<Mutex<ort::session::Session>>,
}

#[derive(Debug, Clone)]
struct LabelSet {
    id_to_label: HashMap<usize, String>,
}

#[derive(Debug, Deserialize)]
struct ModelConfig {
    #[serde(default)]
    id2label: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct TokenizedInput {
    input_ids: Vec<i64>,
    attention_mask: Vec<i64>,
    token_type_ids: Vec<i64>,
    tokens: Vec<String>,
    offsets: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
struct TokenPrediction {
    token_index: usize,
    label: String,
    score: f32,
}

#[derive(Debug, Clone)]
struct MentionSpan {
    entity_type: String,
    start_char: usize,
    end_char: usize,
    score: f32,
}

impl OnnxNerBackend {
    pub fn new(config: OnnxNerConfig) -> Result<Self> {
        if config.max_length == 0 {
            bail!("max_length must be greater than zero");
        }

        let tokenizer_path = config.model_dir.join("tokenizer.json");
        let config_path = config.model_dir.join("config.json");
        let model_path = config.model_dir.join("model.onnx");

        let tokenizer = Tokenizer::from_file(&tokenizer_path)
            .map_err(|err| anyhow::anyhow!("load tokenizer {}: {err}", tokenizer_path.display()))?;

        let labels = LabelSet::from_config_file(&config_path)?;

        let session = ort::session::Session::builder()
            .context("create ORT session builder")?
            .commit_from_file(&model_path)
            .with_context(|| format!("load ONNX model: {}", model_path.display()))?;

        eprintln!(
            "gumpla-ner loaded ONNX model: model={} tokenizer={} labels={}",
            model_path.display(),
            tokenizer_path.display(),
            labels.id_to_label.len(),
        );

        Ok(Self {
            config,
            tokenizer,
            labels,
            session: Arc::new(Mutex::new(session)),
        })
    }

    fn tokenize(&self, text: &str) -> Result<TokenizedInput> {
        let encoding = self
            .tokenizer
            .encode(EncodeInput::Single(text.into()), true)
            .map_err(|err| anyhow::anyhow!("tokenize text: {err}"))?;

        let mut input_ids: Vec<i64> = encoding.get_ids().iter().map(|v| *v as i64).collect();
        let mut attention_mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|v| *v as i64)
            .collect();
        let mut token_type_ids: Vec<i64> =
            encoding.get_type_ids().iter().map(|v| *v as i64).collect();
        let mut tokens: Vec<String> = encoding
            .get_tokens()
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut offsets: Vec<(usize, usize)> = encoding.get_offsets().to_vec();

        truncate_to(
            self.config.max_length,
            &mut input_ids,
            &mut attention_mask,
            &mut token_type_ids,
            &mut tokens,
            &mut offsets,
        );

        Ok(TokenizedInput {
            input_ids,
            attention_mask,
            token_type_ids,
            tokens,
            offsets,
        })
    }

    async fn predict(&self, tokenized: &TokenizedInput) -> Result<Vec<TokenPrediction>> {
        let seq_len = tokenized.input_ids.len();
        if seq_len == 0 {
            return Ok(Vec::new());
        }

        let shape = [1usize, seq_len];

        let input_ids =
            ort::value::TensorRef::from_array_view((shape, tokenized.input_ids.as_slice()))?;

        let attention_mask =
            ort::value::TensorRef::from_array_view((shape, tokenized.attention_mask.as_slice()))?;

        let token_type_ids =
            ort::value::TensorRef::from_array_view((shape, tokenized.token_type_ids.as_slice()))?;

        let mut session = self.session.lock().await;

        let outputs = session
            .run(ort::inputs![
                "input_ids" => input_ids,
                "attention_mask" => attention_mask,
                "token_type_ids" => token_type_ids,
            ])
            .context("run ONNX NER inference")?;

        let logits = outputs[0]
            .try_extract_array::<f32>()
            .context("extract logits output tensor")?;

        let shape = logits.shape();
        if shape.len() != 3 {
            bail!("expected logits shape [batch, seq, labels], got {shape:?}");
        }

        let seq = shape[1];
        let label_count = shape[2];
        let usable_seq = seq.min(seq_len);

        let mut predictions = Vec::with_capacity(usable_seq);

        for token_index in 0..usable_seq {
            let mut best_label_id = 0usize;
            let mut best_logit = f32::NEG_INFINITY;
            let mut logits_for_token = Vec::with_capacity(label_count);

            for label_id in 0..label_count {
                let value = logits[[0, token_index, label_id]];
                logits_for_token.push(value);

                if value > best_logit {
                    best_logit = value;
                    best_label_id = label_id;
                }
            }

            let score = softmax_score(best_label_id, &logits_for_token);
            let label = self.labels.label(best_label_id).to_string();

            predictions.push(TokenPrediction {
                token_index,
                label,
                score,
            });
        }

        Ok(predictions)
    }
}

#[async_trait::async_trait]
impl NerBackend for OnnxNerBackend {
    async fn extract_mentions(&self, segment: &TextSegment) -> Result<Vec<NerMention>> {
        let tokenized = self.tokenize(&segment.text)?;
        let predictions = self.predict(&tokenized).await?;
        let spans = build_bio_spans(
            &segment.text,
            &tokenized.tokens,
            &tokenized.offsets,
            &predictions,
            self.config.score_threshold,
        );

        Ok(spans
            .into_iter()
            .filter_map(|span| span.into_mention(&segment.text))
            .collect())
    }
}

impl LabelSet {
    fn from_config_file(path: &PathBuf) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read model config: {}", path.display()))?;
        let parsed: ModelConfig = serde_json::from_str(&raw)
            .with_context(|| format!("parse model config: {}", path.display()))?;

        if parsed.id2label.is_empty() {
            bail!("model config has no id2label map: {}", path.display());
        }

        let mut id_to_label = HashMap::new();
        for (raw_id, label) in parsed.id2label {
            let id: usize = raw_id
                .parse()
                .with_context(|| format!("parse id2label key `{raw_id}`"))?;
            id_to_label.insert(id, label);
        }

        Ok(Self { id_to_label })
    }

    fn label(&self, id: usize) -> &str {
        self.id_to_label.get(&id).map(|s| s.as_str()).unwrap_or("O")
    }
}

impl MentionSpan {
    fn into_mention(self, text: &str) -> Option<NerMention> {
        let surface = text.get(self.start_char..self.end_char)?.trim();
        if surface.is_empty() {
            return None;
        }

        Some(NerMention {
            surface_text: surface.to_string(),
            normalized_text: normalize_surface(surface),
            entity_type: self.entity_type,
            confidence: self.score,
            char_start: self.start_char as u64,
            char_end: self.end_char as u64,
        })
    }
}

fn build_bio_spans(
    text: &str,
    tokens: &[String],
    offsets: &[(usize, usize)],
    predictions: &[TokenPrediction],
    threshold: f32,
) -> Vec<MentionSpan> {
    let mut spans = Vec::new();
    let mut current: Option<OpenSpan> = None;

    for pred in predictions {
        let idx = pred.token_index;
        if idx >= offsets.len() || idx >= tokens.len() {
            continue;
        }

        let (start, end) = offsets[idx];

        // Special tokens usually have zero-width offsets. They cannot form mentions.
        if start == end || start >= text.len() || end > text.len() {
            close_span(&mut spans, current.take(), threshold);
            continue;
        }

        let Some((prefix, entity_type)) = parse_bio_label(&pred.label) else {
            close_span(&mut spans, current.take(), threshold);
            continue;
        };

        match prefix {
            "B" => {
                close_span(&mut spans, current.take(), threshold);
                current = Some(OpenSpan {
                    entity_type: entity_type.to_string(),
                    start_char: start,
                    end_char: end,
                    score_sum: pred.score,
                    token_count: 1,
                });
            }
            "I" => {
                match &mut current {
                    Some(open) if open.entity_type == entity_type => {
                        open.end_char = end;
                        open.score_sum += pred.score;
                        open.token_count += 1;
                    }
                    _ => {
                        // Malformed BIO sequence. Treat I-X without a matching open span as B-X.
                        close_span(&mut spans, current.take(), threshold);
                        current = Some(OpenSpan {
                            entity_type: entity_type.to_string(),
                            start_char: start,
                            end_char: end,
                            score_sum: pred.score,
                            token_count: 1,
                        });
                    }
                }
            }
            _ => {
                close_span(&mut spans, current.take(), threshold);
            }
        }
    }

    close_span(&mut spans, current.take(), threshold);
    spans
}

#[derive(Debug)]
struct OpenSpan {
    entity_type: String,
    start_char: usize,
    end_char: usize,
    score_sum: f32,
    token_count: usize,
}

fn close_span(spans: &mut Vec<MentionSpan>, open: Option<OpenSpan>, threshold: f32) {
    let Some(open) = open else {
        return;
    };

    let score = open.score_sum / open.token_count.max(1) as f32;
    if score < threshold {
        return;
    }

    spans.push(MentionSpan {
        entity_type: normalize_entity_type(&open.entity_type),
        start_char: open.start_char,
        end_char: open.end_char,
        score,
    });
}

fn parse_bio_label(label: &str) -> Option<(&str, &str)> {
    if label == "O" || label.is_empty() {
        return None;
    }

    let (prefix, entity_type) = label.split_once('-')?;
    if entity_type.is_empty() {
        return None;
    }

    Some((prefix, entity_type))
}

fn normalize_entity_type(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "PER" | "PERSON" => "person".to_string(),
        "ORG" | "ORGANIZATION" => "organization".to_string(),
        "LOC" | "LOCATION" | "GPE" => "location".to_string(),
        "MISC" => "misc".to_string(),
        other => other.to_ascii_lowercase(),
    }
}

fn softmax_score(label_id: usize, logits: &[f32]) -> f32 {
    if logits.is_empty() || label_id >= logits.len() {
        return 0.0;
    }

    let max = logits
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, |a, b| a.max(b));
    let denom: f32 = logits.iter().map(|v| (*v - max).exp()).sum();
    if denom == 0.0 {
        return 0.0;
    }

    (logits[label_id] - max).exp() / denom
}

fn truncate_to(
    max_len: usize,
    input_ids: &mut Vec<i64>,
    attention_mask: &mut Vec<i64>,
    token_type_ids: &mut Vec<i64>,
    tokens: &mut Vec<String>,
    offsets: &mut Vec<(usize, usize)>,
) {
    input_ids.truncate(max_len);
    attention_mask.truncate(max_len);
    token_type_ids.truncate(max_len);
    tokens.truncate(max_len);
    offsets.truncate(max_len);
}
