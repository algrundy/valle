use crate::{
    error::CompileError,
    manifest::*,
    parser::{ParsedDeclaration, parse},
    validate::validate,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageProfile {
    Virgil,
    Felix,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorPlane {
    System,
    Workspace,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
}
impl CompileOptions {
    pub const fn system(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::System,
        }
    }
    pub const fn workspace(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Workspace,
        }
    }
}

pub fn compile(source: &str, options: CompileOptions) -> Result<VirlangManifest, CompileError> {
    let parsed = parse(source)?;
    validate(&parsed.declarations, source, options.author_plane)?;
    let mut components = Vec::new();
    let mut subsystems = Vec::new();
    for d in &parsed.declarations {
        match d.kind.as_str() {
            "component" => components.push(lower_component(d, source)?),
            "subsystem" => subsystems.push(lower_subsystem(d, source)?),
            _ => unreachable!(),
        }
    }
    let source_digest = digest(source.as_bytes());
    let unsigned = serde_json::to_vec(&(
        MANIFEST_SCHEMA_VERSION,
        options.profile,
        options.author_plane,
        &source_digest,
        &components,
        &subsystems,
    ))
    .map_err(|e| CompileError::new(format!("could not serialize manifest: {e}"), source, 0))?;
    Ok(VirlangManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        profile: options.profile,
        author_plane: options.author_plane,
        source_digest,
        manifest_digest: digest(&unsigned),
        components,
        subsystems,
    })
}

fn lower_component(d: &ParsedDeclaration, source: &str) -> Result<ComponentManifest, CompileError> {
    let component_type = match opt(d, "type").unwrap_or("worker") {
        "worker" => ComponentType::Worker,
        "fact" => ComponentType::Fact,
        "authority" => ComponentType::Authority,
        "projection" => ComponentType::Projection,
        v => return err(d, source, format!("unsupported component type `{v}`")),
    };
    let version = req(d, "version", source)?.to_owned();
    let implementation = req(d, "implements", source)?.to_owned();
    let accepts = list(opt(d, "accepts"));
    let emits = list(opt(d, "emits"));
    let reads = list(opt(d, "reads"));
    let writes = list(opt(d, "writes"));
    let configuration = extras(d, "component");
    let encoded = serde_json::to_vec(&(
        &d.name,
        component_type,
        &version,
        &implementation,
        &accepts,
        &emits,
        &reads,
        &writes,
        &configuration,
    ))
    .unwrap();
    Ok(ComponentManifest {
        id: d.name.clone(),
        component_type,
        version,
        implementation,
        abi: opt(d, "abi").map(str::to_owned),
        accepts,
        emits,
        reads,
        writes,
        configuration,
        digest: digest(&encoded),
        source_location: d.location,
    })
}
fn lower_subsystem(d: &ParsedDeclaration, source: &str) -> Result<SubsystemManifest, CompileError> {
    let subsystem_type = match opt(d, "type").unwrap_or("processing") {
        "processing" => SubsystemType::Processing,
        "enrichment" => SubsystemType::Enrichment,
        "projection" => SubsystemType::Projection,
        v => return err(d, source, format!("unsupported subsystem type `{v}`")),
    };
    let version = req(d, "version", source)?.to_owned();
    let scope = match opt(d, "scope").unwrap_or("tenant") {
        "public" => Scope::Public,
        "tenant" => Scope::Tenant,
        "public-or-tenant" | "public_or_tenant" => Scope::PublicOrTenant,
        v => return err(d, source, format!("unsupported scope `{v}`")),
    };
    let mut components = Vec::new();
    for value in list(opt(d, "components")) {
        let (path, version) = value.rsplit_once('@').ok_or_else(|| {
            CompileError::new(
                "component bindings require `folder/name@version`",
                source,
                d.location.offset,
            )
        })?;
        let (folder, component) = path.split_once('/').ok_or_else(|| {
            CompileError::new(
                "component bindings require a typed folder",
                source,
                d.location.offset,
            )
        })?;
        components.push(ComponentBinding {
            folder: folder.into(),
            component: component.into(),
            version: version.into(),
        });
    }
    let document_types = list(opt(d, "document_types"));
    let external_inputs = list(opt(d, "external_inputs"));
    let external_outputs = list(opt(d, "external_outputs"));
    let configuration = extras(d, "subsystem");
    let encoded = serde_json::to_vec(&(
        &d.name,
        subsystem_type,
        &version,
        &components,
        &document_types,
        &external_inputs,
        &external_outputs,
        scope,
        &configuration,
    ))
    .unwrap();
    Ok(SubsystemManifest {
        id: d.name.clone(),
        subsystem_type,
        version,
        components,
        document_types,
        external_inputs,
        external_outputs,
        scope,
        configuration,
        digest: digest(&encoded),
        source_location: d.location,
    })
}
fn req<'a>(d: &'a ParsedDeclaration, n: &str, s: &str) -> Result<&'a str, CompileError> {
    opt(d, n).ok_or_else(|| {
        CompileError::new(
            format!("`{}` requires field `{n}`", d.kind),
            s,
            d.location.offset,
        )
    })
}
fn opt<'a>(d: &'a ParsedDeclaration, n: &str) -> Option<&'a str> {
    d.fields.get(n).map(|v| v.trim().trim_matches('"'))
}
fn list(v: Option<&str>) -> Vec<String> {
    v.unwrap_or("")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|x| x.trim().trim_matches('"').to_owned())
        .filter(|x| !x.is_empty())
        .collect()
}
fn extras(d: &ParsedDeclaration, kind: &str) -> BTreeMap<String, String> {
    let known = known_fields(kind);
    d.fields
        .iter()
        .filter(|(k, _)| !known.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
fn err<T>(d: &ParsedDeclaration, s: &str, m: String) -> Result<T, CompileError> {
    Err(CompileError::new(m, s, d.location.offset))
}
