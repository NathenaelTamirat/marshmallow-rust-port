//! CPython 3.12 Unicode predicates needed by the numeric grammars
//! (`str.isspace`, `str.strip()`, `Py_UNICODE_TODECIMAL`), backed by tables measured from
//! the reference interpreter (`tools/gen_tables.py` → `generated.rs`).

use crate::generated::{PY_DECIMAL, PY_ISDIGIT, PY_SPACE};

/// `ch.isdigit()` (Numeric_Type = Decimal or Digit, e.g. also `²`).
#[inline]
pub fn is_digit(ch: char) -> bool {
    let c = ch as u32;
    if c < 0x80 {
        return ch.is_ascii_digit();
    }
    let idx = PY_ISDIGIT.partition_point(|&(first, _)| first <= c);
    idx > 0 && c <= PY_ISDIGIT[idx - 1].1
}

/// `ch.isspace()` / `Py_UNICODE_ISSPACE(ch)`.
#[inline]
pub fn is_space(ch: char) -> bool {
    let c = ch as u32;
    if c < 0x80 {
        return matches!(c, 0x09..=0x0D | 0x1C..=0x20);
    }
    PY_SPACE.binary_search(&c).is_ok()
}

/// `Py_UNICODE_TODECIMAL(ch)` (the digits `int()`/`float()` accept), or `None`.
#[inline]
pub fn decimal_value(ch: char) -> Option<u8> {
    let c = ch as u32;
    if c < 0x80 {
        return if ch.is_ascii_digit() {
            Some(c as u8 - b'0')
        } else {
            None
        };
    }
    let idx = PY_DECIMAL.partition_point(|&(first, _, _)| first <= c);
    if idx == 0 {
        return None;
    }
    let (first, last, v) = PY_DECIMAL[idx - 1];
    if c <= last {
        Some(v + (c - first) as u8)
    } else {
        None
    }
}

/// `s.strip()` with no argument (strips `str.isspace()` characters).
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `_PyUnicode_TransformDecimalAndSpaceToASCII`: whitespace → `' '`, Unicode decimal
/// digits → ASCII digits, other non-ASCII → `'?'`, ASCII unchanged.
pub fn transform_decimal_and_space(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_ascii() {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if (ch as u32) < 0x80 {
            out.push(ch);
        } else if is_space(ch) {
            out.push(' ');
        } else if let Some(d) = decimal_value(ch) {
            out.push((b'0' + d) as char);
        } else {
            out.push('?');
        }
    }
    std::borrow::Cow::Owned(out)
}

/// `Py_ISSPACE` (ASCII whitespace used by the C-level number parsers after the transform).
#[inline]
pub fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basics() {
        assert!(is_space('\u{3000}'));
        assert!(is_space('\u{1f}'));
        assert!(!is_space('\u{200b}'));
        assert_eq!(decimal_value('٣'), Some(3));
        assert_eq!(decimal_value('５'), Some(5));
        assert_eq!(decimal_value('²'), None);
        assert_eq!(py_strip("\u{2003} a b\u{85}"), "a b");
    }
}
