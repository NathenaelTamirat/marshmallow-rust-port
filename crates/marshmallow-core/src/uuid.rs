//! Reference: CPython 3.12 `uuid.UUID.__init__(hex=...)` and `UUID.__str__`.
//! CONTRACT: signatures fixed.

use crate::number::{scan_int_ascii, IntScan};
use crate::pyunicode::transform_decimal_and_space;

/// `uuid.UUID(s).int`: strips `urn:`/`uuid:` prefixes, braces, hyphens exactly as
/// `hex.replace('urn:', '').replace('uuid:', '').strip('{}').replace('-', '')`, then
/// requires exactly 32 hex digits (as `int(hex, 16)` accepts them; note `int()` would
/// accept `_` and surrounding whitespace and a sign — replicate CPython exactly).
/// `Err(())` where CPython raises `ValueError`.
#[allow(clippy::result_unit_err)]
pub fn parse_uuid(s: &str) -> Result<u128, ()> {
    // Fast path: canonical 36-char form / plain 32 hex digits.
    if let Some(v) = fast_parse(s) {
        return Ok(v);
    }
    let h = s.replace("urn:", "").replace("uuid:", "");
    let h = h.trim_matches(|c| c == '{' || c == '}').replace('-', "");
    // `len(hex) != 32` counts code points.
    if h.chars().count() != 32 {
        return Err(());
    }
    let t = transform_decimal_and_space(&h);
    match scan_int_ascii(t.as_bytes(), 16) {
        // `if not 0 <= int < 1<<128: raise ValueError` (a '-' sign cannot survive the
        // hyphen removal, but keep the check for exactness).
        IntScan::Small { neg, mag } => {
            if neg && mag != 0 {
                Err(())
            } else {
                Ok(mag)
            }
        }
        IntScan::Big | IntScan::Invalid => Err(()),
    }
}

#[inline]
fn hexval(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn fast_parse(s: &str) -> Option<u128> {
    let b = s.as_bytes();
    let mut v: u128 = 0;
    match b.len() {
        36 => {
            for (i, &c) in b.iter().enumerate() {
                if matches!(i, 8 | 13 | 18 | 23) {
                    if c != b'-' {
                        return None;
                    }
                } else {
                    v = (v << 4) | hexval(c)? as u128;
                }
            }
            Some(v)
        }
        32 => {
            for &c in b {
                v = (v << 4) | hexval(c)? as u128;
            }
            Some(v)
        }
        _ => None,
    }
}

/// `str(uuid.UUID(int=v))` → `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` lowercase.
pub fn format_uuid(v: u128) -> String {
    let h = format!("{:032x}", v);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quirks() {
        let a31 = "a".repeat(31);
        assert_eq!(
            parse_uuid(&format!("+{a31}")),
            Ok(u128::from_str_radix(&a31, 16).unwrap())
        );
        assert!(parse_uuid(&format!(" {a31}")).is_ok());
        assert!(parse_uuid(&format!("{a31}\u{3000}")).is_ok());
        assert!(parse_uuid(&format!("0x{}", "a".repeat(30))).is_ok());
        assert!(parse_uuid(&format!("0x_{}", "a".repeat(29))).is_ok());
        assert!(parse_uuid(&format!("{}_a", "a".repeat(30))).is_ok());
        assert_eq!(
            parse_uuid(&"٣".repeat(32)),
            Ok(u128::from_str_radix(&"3".repeat(32), 16).unwrap())
        );
        assert!(parse_uuid(&format!("{{{{{}}}", "a".repeat(32))).is_ok());
        assert!(parse_uuid(&format!("urn:uuid:{}", "a".repeat(32))).is_ok());
        assert!(parse_uuid(&"g".repeat(32)).is_err());
        assert!(parse_uuid("").is_err());
        assert_eq!(
            format_uuid(parse_uuid("12345678-1234-5678-1234-567812345678").unwrap()),
            "12345678-1234-5678-1234-567812345678"
        );
    }
}
