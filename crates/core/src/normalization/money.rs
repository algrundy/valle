use rust_decimal::Decimal;

pub fn normalize_money(input: &str) -> Option<String> {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();

    if cleaned.is_empty() || cleaned == "-" || cleaned == "." {
        return None;
    }

    let value = match Decimal::from_str_exact(&cleaned) {
        Ok(v) => v,
        Err(_) => return None,
    };

    Some(format!("{value:.2}"))
}

pub fn money_cents(input: &str) -> Option<i64> {
    let normalized = normalize_money(input)?;
    let value: f64 = normalized.parse().ok()?;

    Some((value * 100.0).round() as i64)
}
