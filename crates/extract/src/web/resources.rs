use anyhow::Result;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use url::Url;

#[derive(Debug, Clone, Serialize)]
pub struct ExtractedResource {
    pub id: String,
    pub url: String,
    pub normalized_url: String,
    pub resource_type: ResourceType,
    pub relationship_type: RelationshipType,
    pub priority: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceType {
    Stylesheet,
    Script,
    Image,
    Font,
    Media,
    Iframe,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipType {
    Stylesheet,
    Script,
    Image,
    SrcsetImage,
    Preload,
    Icon,
    Media,
    Iframe,
    Other,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResourceExtractionOptions {
    pub max_resources: usize,
    pub include_cross_origin: bool,
    pub include_iframes: bool,
}

impl Default for ResourceExtractionOptions {
    fn default() -> Self {
        Self {
            max_resources: 50,
            include_cross_origin: true,
            include_iframes: false,
        }
    }
}

pub fn extract_resources(
    page_url: &str,
    html: &str,
    options: ResourceExtractionOptions,
) -> Result<Vec<ExtractedResource>> {
    let base = Url::parse(page_url)?;
    let doc = Html::parse_document(html);

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    extract_attr(
        &doc,
        &base,
        "link[href]",
        "href",
        ResourceType::Stylesheet,
        RelationshipType::Stylesheet,
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_attr(
        &doc,
        &base,
        "script[src]",
        "src",
        ResourceType::Script,
        RelationshipType::Script,
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_attr(
        &doc,
        &base,
        "img[src]",
        "src",
        ResourceType::Image,
        RelationshipType::Image,
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_srcset(
        &doc,
        &base,
        "img[srcset]",
        "srcset",
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_attr(
        &doc,
        &base,
        "source[src]",
        "src",
        ResourceType::Media,
        RelationshipType::Media,
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_srcset(
        &doc,
        &base,
        "source[srcset]",
        "srcset",
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_attr(
        &doc,
        &base,
        "video[src]",
        "src",
        ResourceType::Media,
        RelationshipType::Media,
        &mut seen,
        &mut out,
        &options,
    )?;

    extract_attr(
        &doc,
        &base,
        "audio[src]",
        "src",
        ResourceType::Media,
        RelationshipType::Media,
        &mut seen,
        &mut out,
        &options,
    )?;

    if options.include_iframes {
        extract_attr(
            &doc,
            &base,
            "iframe[src]",
            "src",
            ResourceType::Iframe,
            RelationshipType::Iframe,
            &mut seen,
            &mut out,
            &options,
        )?;
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn extract_attr(
    doc: &Html,
    base: &Url,
    selector: &str,
    attr: &str,
    resource_type: ResourceType,
    relationship_type: RelationshipType,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedResource>,
    options: &ResourceExtractionOptions,
) -> Result<()> {
    let selector = Selector::parse(selector)
        .map_err(|err| anyhow::anyhow!("invalid selector {selector}: {err}"))?;

    for element in doc.select(&selector) {
        if out.len() >= options.max_resources {
            break;
        }

        let Some(raw) = element.value().attr(attr) else {
            continue;
        };

        push_resource(
            base,
            raw,
            resource_type.clone(),
            relationship_type.clone(),
            seen,
            out,
            options,
        );
    }

    Ok(())
}

fn extract_srcset(
    doc: &Html,
    base: &Url,
    selector: &str,
    attr: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedResource>,
    options: &ResourceExtractionOptions,
) -> Result<()> {
    let selector = Selector::parse(selector)
        .map_err(|err| anyhow::anyhow!("invalid selector {selector}: {err}"))?;

    for element in doc.select(&selector) {
        if out.len() >= options.max_resources {
            break;
        }

        let Some(srcset) = element.value().attr(attr) else {
            continue;
        };

        for part in srcset.split(',') {
            if out.len() >= options.max_resources {
                break;
            }

            let raw_url = part.split_whitespace().next().unwrap_or("");
            if raw_url.is_empty() {
                continue;
            }

            push_resource(
                base,
                raw_url,
                ResourceType::Image,
                RelationshipType::SrcsetImage,
                seen,
                out,
                options,
            );
        }
    }

    Ok(())
}

fn push_resource(
    base: &Url,
    raw: &str,
    resource_type: ResourceType,
    relationship_type: RelationshipType,
    seen: &mut HashSet<String>,
    out: &mut Vec<ExtractedResource>,
    options: &ResourceExtractionOptions,
) {
    let Ok(resolved) = base.join(raw) else {
        return;
    };

    if !options.include_cross_origin && resolved.domain() != base.domain() {
        return;
    }

    let normalized = normalize_url(resolved);

    if !seen.insert(normalized.clone()) {
        return;
    }

    let id = stable_id(&normalized);

    out.push(ExtractedResource {
        id,
        url: raw.to_string(),
        normalized_url: normalized,
        resource_type,
        relationship_type,
        priority: out.len() as i64,
    });
}

fn normalize_url(mut url: Url) -> String {
    url.set_fragment(None);
    url.to_string()
}

fn stable_id(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    format!("res_{}", hex::encode(digest))
}
