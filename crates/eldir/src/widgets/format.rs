//! Text for values.

/// Bytes as hex pairs, such as "B5 62 01 07". Shows at most `max` bytes and
/// then how many more there are.
pub fn hex(bytes: &[u8], max: usize) -> String {
    let shown = &bytes[..bytes.len().min(max)];
    let mut text = shown
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes.len() > max {
        text.push_str(&format!(" … +{}", bytes.len() - max));
    }
    text
}

/// A byte count with a unit, such as "1.5 MB".
pub fn byte_count(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_hex_and_byte_counts() {
        assert_eq!(hex(&[0xB5, 0x62, 0x01], 8), "B5 62 01");
        assert_eq!(hex(&[0xB5, 0x62, 0x01, 0x07, 0x5C], 2), "B5 62 … +3");
        assert_eq!(hex(&[], 4), "");

        assert_eq!(byte_count(999), "999 B");
        assert_eq!(byte_count(1000), "1.0 KB");
        assert_eq!(byte_count(328_525), "328.5 KB");
        assert_eq!(byte_count(2_500_000_000), "2.5 GB");
    }
}
