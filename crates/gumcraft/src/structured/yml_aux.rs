use serde_yaml::Value;

pub fn yaml_files_have_templates(doc: &Value) -> bool {
    yaml_path(doc, &["files"])
        .and_then(|value| value.as_sequence())
        .map(|files| {
            files.iter().any(|file| {
                yaml_path(file, &["url"])
                    .and_then(|value| value.as_str())
                    .map(|url| url.contains('{') && url.contains('}'))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn yaml_path<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;

    for key in path {
        current = current.get(*key)?;
    }

    Some(current)
}

pub trait YamlValueExt {
    fn as_str_val(&self) -> anyhow::Result<&str>;
    fn as_i64_val(&self) -> anyhow::Result<i64>;
    fn as_bool_val(&self) -> anyhow::Result<bool>;
    fn as_f64_val(&self) -> anyhow::Result<f64>;
}

impl YamlValueExt for serde_yaml::Value {
    fn as_str_val(&self) -> anyhow::Result<&str> {
        self.as_str()
            .ok_or_else(|| anyhow::anyhow!("expected string, got {:?}", self))
    }
    fn as_i64_val(&self) -> anyhow::Result<i64> {
        self.as_i64()
            .ok_or_else(|| anyhow::anyhow!("expected integer, got {:?}", self))
    }
    fn as_bool_val(&self) -> anyhow::Result<bool> {
        self.as_bool()
            .ok_or_else(|| anyhow::anyhow!("expected bool, got {:?}", self))
    }
    fn as_f64_val(&self) -> anyhow::Result<f64> {
        self.as_f64()
            .ok_or_else(|| anyhow::anyhow!("expected number, got {:?}", self))
    }
}
