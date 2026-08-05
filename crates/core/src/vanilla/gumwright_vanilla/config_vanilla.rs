use crate::vanilla::gumwright_vanilla::gen_toml_vanilla::{
    GumcraftExportSection, GumcraftIncludeSection, GumcraftOutputSection, GumcraftTomlSection,
};

pub struct GenerateGumcraftConfig {
    pub config_path: String,
    pub force: bool,
}

#[derive(Debug, serde::Deserialize)]
pub struct GumcraftGenerateToml {
    pub gumcraft: GumcraftTomlSection,
    pub output: Option<GumcraftOutputSection>,
    #[serde(default)]
    pub geo: Option<GumcraftGeoSection>,
    pub exports: Vec<GumcraftExportSection>,
    pub include: GumcraftIncludeSection,
}

#[derive(Debug, serde::Deserialize, Default)]
pub struct GumcraftGeoSection {
    pub states_geojson: Option<String>,

    pub zip_geojson: Option<String>,

    pub zip_state: Option<String>,

    #[serde(default)]
    pub include_boundaries: bool,
}
