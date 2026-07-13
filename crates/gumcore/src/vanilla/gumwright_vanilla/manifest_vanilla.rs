use super::config_vanilla::GumcraftGenerateToml;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestGumcraftSection {
    pub id: String,
    pub name: String,
    pub version: String,
    pub format_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestGraphSection {
    pub node_files: Vec<String>,
    pub relationship_files: Vec<String>,
    pub header_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestBuildSection {
    pub generator: String,
    pub generator_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GumcraftManifest {
    pub gumcraft: ManifestGumcraftSection,
    pub graph: ManifestGraphSection,
    pub build: ManifestBuildSection,
}

impl GumcraftManifest {
    pub fn from_generate_config(
        config: &GumcraftGenerateToml,
        node_files: Vec<String>,
        relationship_files: Vec<String>,
        header_files: Vec<String>,
    ) -> Self {
        Self {
            gumcraft: ManifestGumcraftSection {
                id: config.gumcraft.id.clone(),
                name: config.gumcraft.name.clone(),
                version: config.gumcraft.version.clone(),
                format_version: config.gumcraft.format_version.clone(),
            },
            graph: ManifestGraphSection {
                node_files,
                relationship_files,
                header_files,
            },
            build: ManifestBuildSection {
                generator: "olictl".to_string(),
                generator_version: env!("CARGO_PKG_VERSION").to_string(),
            },
        }
    }
}
