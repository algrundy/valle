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
