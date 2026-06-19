pub fn normalize_yyyymmdd(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();

    if digits.len() != 8 {
        return None;
    }

    let year = &digits[0..4];
    let month = &digits[4..6];
    let day = &digits[6..8];

    Some(format!("{year}-{month}-{day}"))
}

pub fn normalize_mmddyyyy(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();

    if digits.len() != 8 {
        return None;
    }

    let month = &digits[0..2];
    let day = &digits[2..4];
    let year = &digits[4..8];

    Some(format!("{year}-{month}-{day}"))
}

pub fn normalize_iso_date(input: &str) -> Option<String> {
    let s = input.trim();

    if s.len() == 10 {
        let bytes = s.as_bytes();

        if bytes[4] == b'-' && bytes[7] == b'-' {
            return Some(s.to_string());
        }
    }

    None
}

pub fn normalize_date(input: &str) -> Option<String> {
    normalize_iso_date(input)
        .or_else(|| normalize_yyyymmdd(input))
        .or_else(|| normalize_mmddyyyy(input))
}
