//! Duration parsing for timed roles and temporary moderation (`2h30m`, `7d`).

use anyhow::{anyhow, bail, Context, Result};

/// Parses a duration made of one or more `<number><unit>` parts, where unit is
/// `s`, `m`, `h`, `d` or `w`, into seconds. The result must be at least 1 second.
pub fn parse_duration(input: &str) -> Result<u64> {
    let text = input.trim();
    if text.is_empty() {
        bail!("duration is empty");
    }
    let mut total: u64 = 0;
    let mut number = String::new();
    let mut parts = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        let multiplier: u64 = match ch.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 60 * 60,
            'd' => 24 * 60 * 60,
            'w' => 7 * 24 * 60 * 60,
            other => bail!("unknown duration unit '{other}' in \"{input}\" (use s, m, h, d or w)"),
        };
        if number.is_empty() {
            bail!("missing number before '{ch}' in \"{input}\"");
        }
        let n: u64 = number
            .parse()
            .with_context(|| format!("number too large in duration \"{input}\""))?;
        number.clear();
        let part = n
            .checked_mul(multiplier)
            .ok_or_else(|| anyhow!("duration \"{input}\" is too large"))?;
        total = total
            .checked_add(part)
            .ok_or_else(|| anyhow!("duration \"{input}\" is too large"))?;
        parts += 1;
    }
    if !number.is_empty() {
        bail!("duration \"{input}\" is missing a unit (use s, m, h, d or w)");
    }
    if parts == 0 || total == 0 {
        bail!("duration must be at least one second, got \"{input}\"");
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_combined_units() {
        assert_eq!(parse_duration("30s").unwrap(), 30);
        assert_eq!(parse_duration("2h30m").unwrap(), 9000);
        assert_eq!(parse_duration("1d").unwrap(), 86_400);
        assert_eq!(parse_duration("1w").unwrap(), 604_800);
        assert_eq!(parse_duration(" 5m ").unwrap(), 300);
    }

    #[test]
    fn rejects_empty_zero_missing_units_and_unknown_units() {
        assert!(parse_duration("").is_err());
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("10").is_err());
        assert!(parse_duration("5x").is_err());
        assert!(parse_duration("h").is_err());
    }
}
