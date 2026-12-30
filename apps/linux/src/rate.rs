// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Rates as the settings take them, such as `50 Mbps` or `1.5 MiBps`.

/// Bytes per second times 8: a bit rate is whole in it. The larger first.
const UNITS: [(&str, u128); 9] = [
    ("GBps", 8_000_000_000),
    ("Gbps", 1_000_000_000),
    ("MiBps", 8 << 20),
    ("MBps", 8_000_000),
    ("Mbps", 1_000_000),
    ("KiBps", 8 << 10),
    ("KBps", 8_000),
    ("Kbps", 1_000),
    ("Bps", 8),
];

/// `bytes` per second in the largest unit that holds it whole.
pub fn format(bytes: u64) -> String {
    let n = u128::from(bytes) * 8;
    let (unit, size) = UNITS
        .into_iter()
        .find(|(_, size)| n >= *size && n % size == 0)
        .unwrap_or(("Bps", 8));
    format!("{} {unit}", n / size)
}

/// The bytes per second `text` says, at least 1 for a rate above 0. The
/// case of a unit's `b` tells bits from bytes; no other letter's matters.
pub fn parse(text: &str) -> Option<u64> {
    let text = text.trim().replace(',', "");
    let at = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = text.split_at_checked(at)?;
    let unit = unit.trim();
    let (_, size) = UNITS.into_iter().find(|(name, _)| {
        name.eq_ignore_ascii_case(unit) && name.contains('B') == unit.contains('B')
    })?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if fraction.len() > 9 || whole.len() > 20 {
        return None;
    }
    let scale = 10u128.pow(u32::try_from(fraction.len()).ok()?);
    let n = format!("{whole}{fraction}").parse::<u128>().ok()?;
    let bytes = (n * size).div_ceil(scale * 8);
    u64::try_from(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_read_back() {
        for (text, bytes) in [
            ("50mbps", 6_250_000),
            ("50 MBps", 50_000_000),
            ("1.5 MiBps", 1_572_864),
            ("1,000Kbps", 125_000),
            ("0 Bps", 0),
            ("0.001 Kbps", 1),
        ] {
            assert_eq!(parse(text), Some(bytes), "{text}");
            assert_eq!(parse(&format(bytes)), Some(bytes), "{text}");
        }
        assert_eq!(format(6_250_000), "50 Mbps");
        for bad in [
            "",
            "50",
            "mbps",
            "1.2.3 Bps",
            "-1 Bps",
            "99999999999999999999 GBps",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
