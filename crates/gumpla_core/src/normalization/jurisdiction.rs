use crate::normalization::text::normalize_upper_token;

pub fn normalize_state_code(input: &str) -> Option<String> {
    let s = normalize_upper_token(input);

    if s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(s);
    }

    match s.as_str() {
        "MINNESOTA" => Some("MN".to_string()),
        "WISCONSIN" => Some("WI".to_string()),
        "IOWA" => Some("IA".to_string()),
        "NORTH DAKOTA" => Some("ND".to_string()),
        "SOUTH DAKOTA" => Some("SD".to_string()),
        "ILLINOIS" => Some("IL".to_string()),
        "MICHIGAN" => Some("MI".to_string()),
        "UNITED STATES" | "USA" | "US" => Some("US".to_string()),
        _ => None,
    }
}

pub fn normalize_country_code(input: &str) -> Option<String> {
    let s = normalize_upper_token(input);

    match s.as_str() {
        "US" | "USA" | "UNITED STATES" | "UNITED STATES OF AMERICA" => Some("US".to_string()),
        "CA" | "CANADA" => Some("CA".to_string()),
        _ if s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()) => Some(s),
        _ => None,
    }
}
