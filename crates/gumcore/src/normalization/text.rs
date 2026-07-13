pub fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn normalize_text(input: &str) -> String {
    normalize_whitespace(input).trim().to_string()
}

pub fn normalize_upper_token(input: &str) -> String {
    normalize_whitespace(input).trim().to_ascii_uppercase()
}

pub fn normalize_name(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() || c == '&' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();

    normalize_whitespace(&cleaned).to_ascii_uppercase()
}

pub fn empty_as_none(input: &str) -> Option<String> {
    let s = normalize_text(input);
    if s.is_empty() { None } else { Some(s) }
}
