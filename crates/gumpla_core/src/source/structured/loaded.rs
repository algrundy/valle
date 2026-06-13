use crate::source::structured::spec::StructuredSourceSpec;

pub struct LoadedSource {
    pub spec: StructuredSourceSpec,
    pub doc: serde_yaml::Value,
}
