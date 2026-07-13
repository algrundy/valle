use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct GumcraftTomlSection {
    pub id: String,
    pub name: String,
    pub version: String,
    pub format_version: String,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftOutputSection {
    pub dir: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftExportSection {
    pub name: String,

    pub spec: String,

    pub data: String,

    #[serde(default)]
    pub delimiter: Option<char>,

    #[serde(default)]
    pub headers: Option<bool>,

    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftIncludeSection {
    #[serde(default)]
    pub nodes: Vec<GumcraftIncludeNode>,

    #[serde(default)]
    pub relationships: Vec<GumcraftIncludeRelationship>,

    #[serde(default)]
    pub headers: Vec<GumcraftIncludeHeader>,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftIncludeHeader {
    pub from: String,
    pub file: String,
    pub r#as: String,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftIncludeNode {
    /// which import this comes from
    pub from: String,

    /// file inside that import's out_dir (e.g. contributor.csv)
    pub file: String,

    /// final filename inside Gumcraft/nodes/
    pub r#as: String,
}

#[derive(Debug, Deserialize)]
pub struct GumcraftIncludeRelationship {
    pub from: String,
    pub file: String,
    pub r#as: String,
}
