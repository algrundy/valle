use anyhow::{Result, anyhow};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct SelectorRule {
    pub name: String,
    pub selector: String,
    pub mode: SelectorMode,

    #[serde(default)]
    pub attribute: Option<String>,

    #[serde(default)]
    pub multiple: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectorMode {
    Text,
    Html,
    Attr,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectorResult {
    pub name: String,
    pub values: Vec<String>,
}

pub fn extract_selectors_from_html(
    html: &str,
    rules: &[SelectorRule],
) -> Result<Vec<SelectorResult>> {
    let doc = Html::parse_document(html);
    let mut out = Vec::with_capacity(rules.len());

    for rule in rules {
        let selector = Selector::parse(&rule.selector)
            .map_err(|err| anyhow!("invalid selector {}: {err}", rule.selector))?;

        let mut values = Vec::new();

        for element in doc.select(&selector) {
            let value = match rule.mode {
                SelectorMode::Text => element
                    .text()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),

                SelectorMode::Html => element.inner_html(),

                SelectorMode::Attr => {
                    let attr = rule.attribute.as_deref().ok_or_else(|| {
                        anyhow!(
                            "selector rule {} uses attr mode but has no attribute",
                            rule.name
                        )
                    })?;

                    element.value().attr(attr).unwrap_or("").to_string()
                }
            };

            if !value.is_empty() {
                values.push(value);
            }

            if !rule.multiple {
                break;
            }
        }

        out.push(SelectorResult {
            name: rule.name.clone(),
            values,
        });
    }

    Ok(out)
}

pub fn extract_title(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("title").ok()?;

    doc.select(&selector)
        .next()
        .map(|el| el.text().collect::<Vec<_>>().join(" "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn extract_visibleish_text(html: &str) -> String {
    let doc = Html::parse_document(html);
    let body_selector = Selector::parse("body").unwrap();

    let text = doc
        .select(&body_selector)
        .flat_map(|body| body.text())
        .collect::<Vec<_>>()
        .join(" ");

    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
