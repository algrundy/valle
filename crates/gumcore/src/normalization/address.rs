use crate::normalization::jurisdiction::normalize_state_code;
use crate::normalization::text::{normalize_text, normalize_upper_token};

pub fn normalize_address_line(input: &str) -> String {
    let s = normalize_upper_token(input);

    s.replace(".", "")
        .replace(",", "")
        .replace(" AVENUE", " AVE")
        .replace(" STREET", " ST")
        .replace(" ROAD", " RD")
        .replace(" DRIVE", " DR")
        .replace(" LANE", " LN")
        .replace(" BOULEVARD", " BLVD")
        .replace(" COURT", " CT")
        .replace(" HIGHWAY", " HWY")
}

pub fn normalize_city(input: &str) -> String {
    normalize_upper_token(input)
}

pub fn normalize_zip(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();

    match digits.len() {
        5 => Some(digits),
        9 => Some(format!("{}-{}", &digits[0..5], &digits[5..9])),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedAddress {
    pub street_1: String,
    pub street_2: Option<String>,
    pub city: String,
    pub state: Option<String>,
    pub zip: Option<String>,
}

pub fn normalize_address(
    street_1: &str,
    street_2: Option<&str>,
    city: &str,
    state: &str,
    zip: &str,
) -> NormalizedAddress {
    NormalizedAddress {
        street_1: normalize_address_line(street_1),
        street_2: street_2
            .map(normalize_text)
            .filter(|s| !s.is_empty())
            .map(|s| normalize_address_line(&s)),
        city: normalize_city(city),
        state: normalize_state_code(state),
        zip: normalize_zip(zip),
    }
}
