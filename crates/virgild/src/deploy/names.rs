/// Produces a DNS-label-safe Kubernetes resource name.
pub fn resource_name(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('-');
    let normalized = if normalized.is_empty() {
        "virgil"
    } else {
        normalized
    };
    normalized
        .chars()
        .take(63)
        .collect::<String>()
        .trim_end_matches('-')
        .into()
}
