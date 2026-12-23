//! Reference: CPython 3.12 `float.__repr__` (shortest round-trip, `repr` exponent rules),
//! `float(str)` and `int(str)` string grammars (whitespace stripping incl. Unicode
//! whitespace, `_` digit separators, Unicode decimal digits, `inf`/`infinity`/`nan`).
//! CONTRACT: signatures fixed.
//!
//! Implementation notes (mirroring `Objects/floatobject.c` / `Objects/longobject.c`):
//! both `float(str)` and `int(str)` first run `_PyUnicode_TransformDecimalAndSpaceToASCII`
//! (Unicode whitespace → `' '`, Unicode decimal digits → ASCII digits, anything else
//! non-ASCII → invalid), then strip *ASCII* `Py_ISSPACE` characters (so `\x1c`-`\x1f`,
//! which are ASCII but not C-whitespace, are rejected), then apply the C grammar.
//! The Unicode tables are measured from CPython 3.12 (`tools/gen_tables.py`), so every
//! decimal-digit (`Nd`) block of Unicode 15.0 is supported.

use crate::pyunicode::{is_c_space, transform_decimal_and_space};

/// `repr(x)` / `str(x)` for a Python float, e.g. `1e+16`, `1e-05`, `0.1`, `inf`, `nan`, `-0.0`.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    // Rust's `{:e}` yields the shortest round-tripping digit string (closest to the true
    // value on ties), the same digits as CPython's `_Py_dg_dtoa(mode=0)`.
    let sci = format!("{:e}", x);
    let (mant, exp) = sci.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exp");
    let (neg, mant) = match mant.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mant),
    };
    let mut digits: String = mant.chars().filter(|c| *c != '.').collect();
    fix_half_even_tie(x, &mut digits, exp);
    let mut out = String::with_capacity(24);
    if neg {
        out.push('-');
    }
    let decpt = exp + 1;
    if !(-4 < decpt && decpt <= 16) {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exp < 0 { '-' } else { '+' });
        let a = exp.unsigned_abs();
        if a < 10 {
            out.push('0');
        }
        out.push_str(&a.to_string());
    } else if decpt <= 0 {
        out.push_str("0.");
        for _ in 0..(-decpt) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let d = decpt as usize;
        if d >= digits.len() {
            out.push_str(&digits);
            for _ in 0..(d - digits.len()) {
                out.push('0');
            }
            out.push_str(".0");
        } else {
            out.push_str(&digits[..d]);
            out.push('.');
            out.push_str(&digits[d..]);
        }
    }
    out
}

/// Minimal unsigned big integer (little-endian u32 limbs) for exact tie detection.
#[derive(PartialEq, Eq)]
struct Big(Vec<u32>);

impl Big {
    fn from_u64(v: u64) -> Big {
        let mut b = Big(vec![v as u32, (v >> 32) as u32]);
        b.trim();
        b
    }
    fn trim(&mut self) {
        while self.0.len() > 1 && *self.0.last().expect("non-empty") == 0 {
            self.0.pop();
        }
    }
    fn mul_small(&mut self, m: u32) {
        let mut carry = 0u64;
        for limb in self.0.iter_mut() {
            let v = *limb as u64 * m as u64 + carry;
            *limb = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
    }
    fn mul_pow5(&mut self, mut e: u32) {
        while e >= 13 {
            self.mul_small(1_220_703_125); // 5^13
            e -= 13;
        }
        if e > 0 {
            self.mul_small(5u32.pow(e));
        }
    }
    fn shl(&mut self, bits: u32) {
        let limbs = (bits / 32) as usize;
        let r = bits % 32;
        if r > 0 {
            let mut carry = 0u32;
            for limb in self.0.iter_mut() {
                let v = *limb;
                *limb = (v << r) | carry;
                carry = v >> (32 - r);
            }
            if carry > 0 {
                self.0.push(carry);
            }
        }
        if limbs > 0 {
            let mut v = vec![0u32; limbs];
            v.extend_from_slice(&self.0);
            self.0 = v;
        }
        self.trim();
    }
}

/// Is `|x| == m * 10^p` exactly?
fn exact_eq(x: f64, m: u64, p: i32) -> bool {
    let bits = x.abs().to_bits();
    let be = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mant, exp2) = if be == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), be - 1075)
    };
    // mant * 2^exp2 == m * 2^p * 5^p
    let mut l = Big::from_u64(mant);
    let mut r = Big::from_u64(m);
    let a2 = exp2 - p;
    if a2 >= 0 {
        l.shl(a2 as u32);
    } else {
        r.shl((-a2) as u32);
    }
    if p >= 0 {
        r.mul_pow5(p as u32);
    } else {
        l.mul_pow5((-p) as u32);
    }
    l == r
}

/// CPython's `_Py_dg_dtoa` mode 0 breaks exact ties between two equally short
/// round-tripping digit strings by round-half-even; Rust's shortest formatter rounds
/// such ties up. Detect the (rare) exact tie and pick the even neighbour.
fn fix_half_even_tie(x: f64, digits: &mut String, exp: i32) {
    let n = digits.len();
    let last = digits.as_bytes()[n - 1] - b'0';
    if last % 2 == 0 || n > 18 {
        return;
    }
    let d_int: u64 = digits.parse().expect("digits");
    // Cheap filter: x must have exactly (n - 1 - exp) + 1 fractional decimal digits.
    let bits = x.abs().to_bits();
    let be = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mant, exp2) = if be == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), be - 1075)
    };
    let frac_bits = -(exp2 + mant.trailing_zeros() as i32);
    let p = exp - n as i32; // value of the midpoint's last digit position
    if frac_bits > 0 && frac_bits != -p {
        return;
    }
    if frac_bits <= 0 && p < 0 {
        return;
    }
    for (cand, mid) in [(d_int - 1, d_int * 10 - 5), (d_int + 1, d_int * 10 + 5)] {
        if !exact_eq(x, mid, p) {
            continue;
        }
        let s = cand.to_string();
        if s.len() != n {
            continue;
        }
        // The even neighbour must round-trip as well.
        let text = format!(
            "{}{}.{}e{}",
            if x < 0.0 { "-" } else { "" },
            &s[..1],
            &s[1..],
            exp
        );
        if text.parse::<f64>().ok() == Some(x) {
            *digits = s.trim_end_matches('0').to_string();
            if digits.is_empty() {
                *digits = "0".into();
            }
        }
        return;
    }
}

fn strip_c_space(b: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = b.len();
    while start < end && is_c_space(b[start]) {
        start += 1;
    }
    while end > start && is_c_space(b[end - 1]) {
        end -= 1;
    }
    &b[start..end]
}

/// `float(s)` for a `str` argument. `None` where CPython raises `ValueError`.
pub fn parse_float(s: &str) -> Option<f64> {
    // Characters the transform maps to '?' can never be valid in the grammar below.
    let t = transform_decimal_and_space(s);
    parse_float_ascii(strip_c_space(t.as_bytes()))
}

/// The `PyOS_string_to_double` grammar plus `_Py_string_to_number_with_underscores`
/// on an already transformed/stripped ASCII buffer.
pub(crate) fn parse_float_ascii(b: &[u8]) -> Option<f64> {
    if b.is_empty() {
        return None;
    }
    // Underscore placement: only between two ASCII digits.
    if b.contains(&b'_') {
        let mut prev = 0u8;
        for &c in b {
            if c == b'_' {
                if !prev.is_ascii_digit() {
                    return None;
                }
            } else if prev == b'_' && !c.is_ascii_digit() {
                return None;
            }
            prev = c;
        }
        if prev == b'_' {
            return None;
        }
    }
    let mut i = 0;
    let mut neg = false;
    if b[0] == b'+' || b[0] == b'-' {
        neg = b[0] == b'-';
        i = 1;
    }
    let rest = &b[i..];
    if rest.eq_ignore_ascii_case(b"inf") || rest.eq_ignore_ascii_case(b"infinity") {
        return Some(if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if rest.eq_ignore_ascii_case(b"nan") {
        // CPython: float('-nan') is a NaN with the sign bit set; repr is 'nan' either way.
        return Some(if neg { -f64::NAN } else { f64::NAN });
    }
    let mut buf: Vec<u8> = Vec::with_capacity(b.len() + 1);
    if neg {
        buf.push(b'-');
    }
    buf.push(b'0'); // harmless leading zero; makes ".5" → "0.5"
    let mut int_digits = 0;
    let mut frac_digits = 0;
    let n = rest.len();
    let mut j = 0;
    while j < n && (rest[j].is_ascii_digit() || rest[j] == b'_') {
        if rest[j] != b'_' {
            buf.push(rest[j]);
            int_digits += 1;
        }
        j += 1;
    }
    if j < n && rest[j] == b'.' {
        buf.push(b'.');
        j += 1;
        while j < n && (rest[j].is_ascii_digit() || rest[j] == b'_') {
            if rest[j] != b'_' {
                buf.push(rest[j]);
                frac_digits += 1;
            }
            j += 1;
        }
        if frac_digits == 0 {
            buf.push(b'0');
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if j < n && (rest[j] == b'e' || rest[j] == b'E') {
        buf.push(b'e');
        j += 1;
        if j < n && (rest[j] == b'+' || rest[j] == b'-') {
            buf.push(rest[j]);
            j += 1;
        }
        let mut exp_digits = 0;
        while j < n && (rest[j].is_ascii_digit() || rest[j] == b'_') {
            if rest[j] != b'_' {
                buf.push(rest[j]);
                exp_digits += 1;
            }
            j += 1;
        }
        if exp_digits == 0 {
            return None;
        }
    }
    if j != n {
        return None;
    }
    let text = std::str::from_utf8(&buf).ok()?;
    text.parse::<f64>().ok()
}

/// Result of the `PyLong_FromString` digit scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntScan {
    /// Magnitude fits in u128.
    Small { neg: bool, mag: u128 },
    /// Valid literal whose magnitude does not fit in u128.
    Big,
    /// CPython raises `ValueError`.
    Invalid,
}

/// `PyLong_FromString(str, &end, base)` for base 10 or 16 on the transformed buffer,
/// including the whitespace/sign/prefix/underscore rules and the end check, plus the
/// `sys.get_int_max_str_digits()` default limit (4300 digits) for base 10.
pub(crate) fn scan_int_ascii(b: &[u8], base: u32) -> IntScan {
    let mut i = 0;
    let n = b.len();
    while i < n && is_c_space(b[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < n && b[i] == b'+' {
        i += 1;
    } else if i < n && b[i] == b'-' {
        neg = true;
        i += 1;
    }
    if base == 16 && i + 1 < n && b[i] == b'0' && (b[i + 1] == b'x' || b[i + 1] == b'X') {
        i += 2;
        if i < n && b[i] == b'_' {
            i += 1;
        }
    }
    if i < n && b[i] == b'_' {
        return IntScan::Invalid;
    }
    let start = i;
    let mut prev = 0u8;
    let mut digits = 0usize;
    let mut mag: u128 = 0;
    let mut overflow = false;
    while i < n {
        let c = b[i];
        if c == b'_' {
            if prev == b'_' {
                return IntScan::Invalid;
            }
        } else {
            let v = match c {
                b'0'..=b'9' => (c - b'0') as u32,
                b'a'..=b'z' => (c - b'a') as u32 + 10,
                b'A'..=b'Z' => (c - b'A') as u32 + 10,
                _ => 100,
            };
            if v >= base {
                break;
            }
            digits += 1;
            if !overflow {
                match mag
                    .checked_mul(base as u128)
                    .and_then(|m| m.checked_add(v as u128))
                {
                    Some(m) => mag = m,
                    None => overflow = true,
                }
            }
        }
        prev = c;
        i += 1;
    }
    if prev == b'_' || i == start {
        return IntScan::Invalid;
    }
    while i < n && is_c_space(b[i]) {
        i += 1;
    }
    if i != n {
        return IntScan::Invalid;
    }
    if base == 10 && digits > 4300 {
        return IntScan::Invalid;
    }
    if overflow {
        IntScan::Big
    } else {
        IntScan::Small { neg, mag }
    }
}

/// `int(s)` (base 10) for a `str` argument, if it fits in i128. `Err(true)` = valid but
/// does not fit in i128; `Err(false)` = CPython raises `ValueError`.
pub fn parse_int(s: &str) -> Result<i128, bool> {
    let t = transform_decimal_and_space(s);
    match scan_int_ascii(t.as_bytes(), 10) {
        IntScan::Invalid => Err(false),
        IntScan::Big => Err(true),
        IntScan::Small { neg, mag } => {
            if neg {
                if mag <= i128::MAX as u128 + 1 {
                    Ok((mag as i128).wrapping_neg())
                } else {
                    Err(true)
                }
            } else if mag <= i128::MAX as u128 {
                Ok(mag as i128)
            } else {
                Err(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_cases() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (0.1, "0.1"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1.5e-7, "1.5e-07"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (123456789012345680.0, "1.2345678901234568e+17"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
            (f64::NAN, "nan"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (12.5, "12.5"),
        ];
        for (x, s) in cases {
            assert_eq!(float_repr(*x), *s);
        }
    }

    #[test]
    fn float_grammar() {
        assert_eq!(parse_float("1_0 "), Some(10.0));
        assert_eq!(parse_float("1.e5"), Some(1e5));
        assert_eq!(parse_float(".5"), Some(0.5));
        assert_eq!(parse_float("-.5"), Some(-0.5));
        assert_eq!(parse_float("5."), Some(5.0));
        assert_eq!(parse_float("."), None);
        assert_eq!(parse_float("1_e1"), None);
        assert_eq!(parse_float("1._5"), None);
        assert_eq!(parse_float("١.٥"), Some(1.5));
        assert_eq!(parse_float("\u{1c}1"), None);
        assert_eq!(parse_float("\u{a0}1.5\u{3000}"), Some(1.5));
        assert_eq!(parse_float("INFINITY"), Some(f64::INFINITY));
        assert!(parse_float("-nan").unwrap().is_nan());
        assert_eq!(parse_float("0x1p3"), None);
        assert_eq!(parse_float("1e400"), Some(f64::INFINITY));
        assert_eq!(
            parse_float("-0").map(|x| x.to_bits()),
            Some((-0.0f64).to_bits())
        );
    }

    #[test]
    fn int_grammar() {
        assert_eq!(parse_int(" -0 "), Ok(0));
        assert_eq!(parse_int("1_000"), Ok(1000));
        assert_eq!(parse_int("1__0"), Err(false));
        assert_eq!(parse_int("_1"), Err(false));
        assert_eq!(parse_int("1_"), Err(false));
        assert_eq!(parse_int("+ 1"), Err(false));
        assert_eq!(parse_int("٣"), Ok(3));
        assert_eq!(parse_int(&"1".repeat(4300)), Err(true));
        assert_eq!(parse_int(&"1".repeat(4301)), Err(false));
        assert_eq!(
            parse_int("-170141183460469231731687303715884105728"),
            Ok(i128::MIN)
        );
        assert_eq!(
            parse_int("170141183460469231731687303715884105728"),
            Err(true)
        );
    }
}
