//! Reference: CPython 3.12 `ipaddress` (strict parsing rules: IPv4 octets without
//! leading zeros, IPv6 `::` compression rules, embedded IPv4, scope ids `%zone`,
//! interface prefix as integer or netmask/hostmask for IPv4).
//! CONTRACT: signatures fixed.
//!
//! This is a line-by-line port of `ipaddress.py` from CPython 3.12.13 (which already
//! contains the backported RFC 4291 IPv4-mapped text form `::ffff:1.2.3.4`). Error
//! strings reproduce the CPython exception messages.

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IpAddr {
    V4(u32),
    /// address bits + optional scope id (text after `%`).
    V6(u128, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IpInterface {
    pub addr: IpAddr,
    pub prefixlen: u8,
}

fn py_repr(s: &str) -> String {
    // Good-enough `repr(str)` for error messages (messages are informational only).
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

fn is_ascii_digits(s: &str) -> bool {
    // `s.isascii() and s.isdigit()` (isdigit is False for the empty string)
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

// ------------------------------------------------------------------ IPv4

fn parse_octet(octet: &str) -> Result<u32, String> {
    if octet.is_empty() {
        return Err("Empty octet not permitted".into());
    }
    if !is_ascii_digits(octet) {
        return Err(format!(
            "Only decimal digits permitted in {}",
            py_repr(octet)
        ));
    }
    if octet.len() > 3 {
        return Err(format!(
            "At most 3 characters permitted in {}",
            py_repr(octet)
        ));
    }
    if octet != "0" && octet.starts_with('0') {
        return Err(format!(
            "Leading zeros are not permitted in {}",
            py_repr(octet)
        ));
    }
    let v: u32 = octet.parse().expect("digits");
    if v > 255 {
        return Err(format!("Octet {} (> 255) not permitted", v));
    }
    Ok(v)
}

/// `_BaseV4._ip_int_from_string`.
fn v4_int_from_string(ip_str: &str) -> Result<u32, String> {
    if ip_str.is_empty() {
        return Err("Address cannot be empty".into());
    }
    let octets: Vec<&str> = ip_str.split('.').collect();
    if octets.len() != 4 {
        return Err(format!("Expected 4 octets in {}", py_repr(ip_str)));
    }
    let mut v: u32 = 0;
    for o in octets {
        match parse_octet(o) {
            Ok(x) => v = (v << 8) | x,
            Err(e) => return Err(format!("{} in {}", e, py_repr(ip_str))),
        }
    }
    Ok(v)
}

/// `ipaddress.IPv4Address(s)`.
pub fn parse_ipv4(s: &str) -> Result<u32, String> {
    if s.contains('/') {
        return Err(format!("Unexpected '/' in {}", py_repr(s)));
    }
    v4_int_from_string(s)
}

// ------------------------------------------------------------------ IPv6

fn parse_hextet(h: &str) -> Result<u128, String> {
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("Only hex digits permitted in {}", py_repr(h)));
    }
    if h.len() > 4 {
        return Err(format!("At most 4 characters permitted in {}", py_repr(h)));
    }
    if h.is_empty() {
        // int('', 16)
        return Err("invalid literal for int() with base 16: ''".into());
    }
    Ok(u128::from_str_radix(h, 16).expect("hex"))
}

/// `_BaseV6._ip_int_from_string`.
fn v6_int_from_string(ip_str: &str) -> Result<u128, String> {
    if ip_str.is_empty() {
        return Err("Address cannot be empty".into());
    }
    let nchars = ip_str.chars().count();
    if nchars > 45 {
        return Err(format!(
            "At most 45 characters expected in {}",
            py_repr(ip_str)
        ));
    }
    const HEXTET_COUNT: usize = 8;
    let max_parts = HEXTET_COUNT + 1;
    // str.split(':', maxsplit=9)
    let mut parts: Vec<String> = ip_str
        .splitn(max_parts + 1, ':')
        .map(str::to_string)
        .collect();
    if parts.len() < 3 {
        return Err(format!("At least 3 parts expected in {}", py_repr(ip_str)));
    }
    if parts.last().expect("non-empty").contains('.') {
        let last = parts.pop().expect("non-empty");
        let v4 = match parse_ipv4(&last) {
            Ok(v) => v,
            Err(e) => return Err(format!("{} in {}", e, py_repr(ip_str))),
        };
        parts.push(format!("{:x}", (v4 >> 16) & 0xFFFF));
        parts.push(format!("{:x}", v4 & 0xFFFF));
    }
    if parts.len() > max_parts {
        return Err(format!(
            "At most {} colons permitted in {}",
            max_parts - 1,
            py_repr(ip_str)
        ));
    }
    let mut skip_index: Option<usize> = None;
    for (i, part) in parts.iter().enumerate().take(parts.len() - 1).skip(1) {
        if part.is_empty() {
            if skip_index.is_some() {
                return Err(format!("At most one '::' permitted in {}", py_repr(ip_str)));
            }
            skip_index = Some(i);
        }
    }
    let (parts_hi, parts_lo, parts_skipped);
    if let Some(si) = skip_index {
        let mut hi = si;
        let mut lo = parts.len() - si - 1;
        if parts[0].is_empty() {
            hi -= 1;
            if hi != 0 {
                return Err(format!(
                    "Leading ':' only permitted as part of '::' in {}",
                    py_repr(ip_str)
                ));
            }
        }
        if parts.last().expect("non-empty").is_empty() {
            lo -= 1;
            if lo != 0 {
                return Err(format!(
                    "Trailing ':' only permitted as part of '::' in {}",
                    py_repr(ip_str)
                ));
            }
        }
        let skipped = HEXTET_COUNT as isize - (hi + lo) as isize;
        if skipped < 1 {
            return Err(format!(
                "Expected at most {} other parts with '::' in {}",
                HEXTET_COUNT - 1,
                py_repr(ip_str)
            ));
        }
        parts_hi = hi;
        parts_lo = lo;
        parts_skipped = skipped as usize;
    } else {
        if parts.len() != HEXTET_COUNT {
            return Err(format!(
                "Exactly {} parts expected without '::' in {}",
                HEXTET_COUNT,
                py_repr(ip_str)
            ));
        }
        if parts[0].is_empty() {
            return Err(format!(
                "Leading ':' only permitted as part of '::' in {}",
                py_repr(ip_str)
            ));
        }
        if parts.last().expect("non-empty").is_empty() {
            return Err(format!(
                "Trailing ':' only permitted as part of '::' in {}",
                py_repr(ip_str)
            ));
        }
        parts_hi = parts.len();
        parts_lo = 0;
        parts_skipped = 0;
    }
    let wrap = |e: String| format!("{} in {}", e, py_repr(ip_str));
    let mut ip: u128 = 0;
    for p in parts.iter().take(parts_hi) {
        ip = (ip << 16) | parse_hextet(p).map_err(wrap)?;
    }
    // `ip_int <<= 16 * parts_skipped` (Python ints are unbounded; only the low 128 bits
    // can be non-zero for valid input because hi + skipped + lo == 8).
    for _ in 0..parts_skipped {
        ip <<= 16;
    }
    for p in &parts[parts.len() - parts_lo..] {
        ip = (ip << 16) | parse_hextet(p).map_err(wrap)?;
    }
    Ok(ip)
}

/// `_BaseV6._split_scope_id`.
fn split_scope_id(ip_str: &str) -> Result<(&str, Option<String>), String> {
    match ip_str.split_once('%') {
        None => Ok((ip_str, None)),
        Some((addr, scope)) => {
            if scope.is_empty() || scope.contains('%') {
                Err(format!("Invalid IPv6 address: \"{}\"", py_repr(ip_str)))
            } else {
                Ok((addr, Some(scope.to_string())))
            }
        }
    }
}

/// `ipaddress.IPv6Address(s)`.
pub fn parse_ipv6(s: &str) -> Result<(u128, Option<String>), String> {
    if s.contains('/') {
        return Err(format!("Unexpected '/' in {}", py_repr(s)));
    }
    let (addr, scope) = split_scope_id(s)?;
    let ip = v6_int_from_string(addr)?;
    Ok((ip, scope))
}

/// `ipaddress.ip_address(s)` (tries v4 then v6).
pub fn parse_ip(s: &str) -> Result<IpAddr, String> {
    if let Ok(v) = parse_ipv4(s) {
        return Ok(IpAddr::V4(v));
    }
    if let Ok((v, scope)) = parse_ipv6(s) {
        return Ok(IpAddr::V6(v, scope));
    }
    Err(format!(
        "{} does not appear to be an IPv4 or IPv6 address",
        py_repr(s)
    ))
}

// ------------------------------------------------------------------ netmasks / interfaces

/// `_split_optional_netmask` + `_split_addr_prefix` for strings.
fn split_addr_prefix(s: &str) -> Result<(&str, Option<&str>), String> {
    let mut it = s.split('/');
    let addr = it.next().expect("split yields one");
    let mask = it.next();
    if it.next().is_some() {
        return Err(format!("Only one '/' permitted in {}", py_repr(s)));
    }
    Ok((addr, mask))
}

fn report_invalid_netmask(m: &str) -> String {
    format!("{} is not a valid netmask", py_repr(m))
}

/// `_prefix_from_prefix_string`.
fn prefix_from_prefix_string(m: &str, max: u32) -> Result<u8, String> {
    if !is_ascii_digits(m) {
        return Err(report_invalid_netmask(m));
    }
    // int() of an ASCII digit string; > 4300 digits raises ValueError (str-digits limit).
    if m.len() > 4300 {
        return Err(report_invalid_netmask(m));
    }
    let t = m.trim_start_matches('0');
    if t.len() > 3 {
        return Err(report_invalid_netmask(m));
    }
    let v: u32 = if t.is_empty() {
        0
    } else {
        t.parse().expect("digits")
    };
    if v > max {
        return Err(report_invalid_netmask(m));
    }
    Ok(v as u8)
}

/// `_prefix_from_ip_int` for IPv4.
fn v4_prefix_from_ip_int(ip: u32) -> Option<u8> {
    let tz = if ip == 0 {
        32
    } else {
        ip.trailing_zeros().min(32)
    };
    let prefixlen = 32 - tz;
    let leading = if tz >= 32 { 0 } else { ip >> tz };
    let all_ones: u64 = (1u64 << prefixlen) - 1;
    if leading as u64 != all_ones {
        return None;
    }
    Some(prefixlen as u8)
}

/// `_BaseV4._make_netmask(str)`.
fn v4_make_netmask(m: &str) -> Result<u8, String> {
    if let Ok(p) = prefix_from_prefix_string(m, 32) {
        return Ok(p);
    }
    // `_prefix_from_ip_string`
    let ip = v4_int_from_string(m).map_err(|_| report_invalid_netmask(m))?;
    if let Some(p) = v4_prefix_from_ip_int(ip) {
        return Ok(p);
    }
    v4_prefix_from_ip_int(ip ^ u32::MAX).ok_or_else(|| report_invalid_netmask(m))
}

/// `ipaddress.IPv4Interface(s)`.
pub fn parse_ipv4_interface(s: &str) -> Result<IpInterface, String> {
    let (addr, mask) = split_addr_prefix(s)?;
    let ip = v4_int_from_string(addr)?;
    let prefixlen = match mask {
        None => 32,
        Some(m) => v4_make_netmask(m)?,
    };
    Ok(IpInterface {
        addr: IpAddr::V4(ip),
        prefixlen,
    })
}

/// `ipaddress.IPv6Interface(s)`.
pub fn parse_ipv6_interface(s: &str) -> Result<IpInterface, String> {
    let (addr, mask) = split_addr_prefix(s)?;
    let (ip, scope) = parse_ipv6(addr)?;
    let prefixlen = match mask {
        None => 128,
        Some(m) => prefix_from_prefix_string(m, 128)?,
    };
    Ok(IpInterface {
        addr: IpAddr::V6(ip, scope),
        prefixlen,
    })
}

/// `ipaddress.ip_interface(s)`.
pub fn parse_ip_interface(s: &str) -> Result<IpInterface, String> {
    if let Ok(i) = parse_ipv4_interface(s) {
        return Ok(i);
    }
    if let Ok(i) = parse_ipv6_interface(s) {
        return Ok(i);
    }
    Err(format!(
        "{} does not appear to be an IPv4 or IPv6 interface",
        py_repr(s)
    ))
}

// ------------------------------------------------------------------ formatting

fn v4_str(ip: u32) -> String {
    let b = ip.to_be_bytes();
    format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3])
}

/// `_BaseV6._string_from_ip_int` (with `_compress_hextets`).
fn v6_string_from_int(ip: u128) -> String {
    let hextets: Vec<u16> = (0..8).map(|i| (ip >> (112 - 16 * i)) as u16).collect();
    let mut best_start: isize = -1;
    let mut best_len = 0usize;
    let mut cur_start: isize = -1;
    let mut cur_len = 0usize;
    for (i, &h) in hextets.iter().enumerate() {
        if h == 0 {
            cur_len += 1;
            if cur_start == -1 {
                cur_start = i as isize;
            }
            if cur_len > best_len {
                best_len = cur_len;
                best_start = cur_start;
            }
        } else {
            cur_len = 0;
            cur_start = -1;
        }
    }
    let strs: Vec<String> = hextets.iter().map(|h| format!("{:x}", h)).collect();
    if best_len > 1 {
        let bs = best_start as usize;
        let be = bs + best_len;
        let mut out: Vec<&str> = Vec::with_capacity(9);
        if bs == 0 {
            out.push("");
        }
        out.extend(strs[..bs].iter().map(String::as_str));
        out.push("");
        out.extend(strs[be..].iter().map(String::as_str));
        if be == 8 {
            out.push("");
        }
        out.join(":")
    } else {
        strs.join(":")
    }
}

fn v4_mapped(ip: u128) -> Option<u32> {
    if (ip >> 32) == 0xFFFF {
        Some(ip as u32)
    } else {
        None
    }
}

/// `IPv6Address.__str__` without the scope.
fn v6_str_noscope(ip: u128) -> String {
    match v4_mapped(ip) {
        Some(v4) => format!("{}:{}", v6_string_from_int(ip >> 32), v4_str(v4)),
        None => v6_string_from_int(ip),
    }
}

fn v6_raw_exploded(ip: u128) -> String {
    let h = format!("{:032x}", ip);
    (0..8)
        .map(|i| &h[i * 4..i * 4 + 4])
        .collect::<Vec<_>>()
        .join(":")
}

/// `.compressed` / `str(addr)` (includes `%scope` for v6).
pub fn format_ip_compressed(a: &IpAddr) -> String {
    match a {
        IpAddr::V4(v) => v4_str(*v),
        IpAddr::V6(v, scope) => {
            let s = v6_str_noscope(*v);
            match scope {
                Some(sc) if !sc.is_empty() => format!("{}%{}", s, sc),
                _ => s,
            }
        }
    }
}

/// `.exploded`, reporting CPython's failure mode: `IPv6Address('fe80::1%eth0').exploded`
/// raises `AddressValueError` in CPython 3.12 (it re-parses `str(self)`, which contains
/// the `%scope`). Returns `Err(message)` in exactly that case.
pub fn format_ip_exploded_checked(a: &IpAddr) -> Result<String, String> {
    match a {
        IpAddr::V6(_, Some(sc)) if !sc.is_empty() => {
            let s = format_ip_compressed(a);
            // Re-run the parse CPython performs to obtain the same error text.
            match v6_int_from_string(&s) {
                Err(e) => Err(e),
                Ok(_) => Ok(format_ip_exploded(a)),
            }
        }
        _ => Ok(format_ip_exploded(a)),
    }
}

/// `.exploded`. For a scoped IPv6 address (where CPython raises, see
/// [`format_ip_exploded_checked`]) this returns the exploded form of the address bits
/// without the scope.
pub fn format_ip_exploded(a: &IpAddr) -> String {
    match a {
        IpAddr::V4(v) => v4_str(*v),
        IpAddr::V6(v, _) => {
            let raw = v6_raw_exploded(*v);
            match v4_mapped(*v) {
                Some(v4) => format!("{}{}", &raw[..30], v4_str(v4)),
                None => raw,
            }
        }
    }
}

/// `IPvXInterface.compressed` → `addr/prefixlen`.
pub fn format_interface_compressed(i: &IpInterface) -> String {
    format!("{}/{}", format_ip_compressed(&i.addr), i.prefixlen)
}

/// `IPvXInterface.exploded`. Reproduces CPython 3.12's quirk that an IPv4-mapped
/// IPv6 interface loses its `/prefixlen` (`'0000:0000:0000:0000:0000:ffff:1.2.3.4'`);
/// the scope id is dropped (CPython explodes `str(self.ip)`).
pub fn format_interface_exploded(i: &IpInterface) -> String {
    match &i.addr {
        IpAddr::V4(v) => format!("{}/{}", v4_str(*v), i.prefixlen),
        IpAddr::V6(v, _) => {
            let raw = format!("{}/{}", v6_raw_exploded(*v), i.prefixlen);
            match v4_mapped(*v) {
                Some(v4) => format!("{}{}", &raw[..30], v4_str(v4)),
                None => raw,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4() {
        assert_eq!(parse_ipv4("1.2.3.4"), Ok(0x01020304));
        assert!(parse_ipv4("01.2.3.4").is_err());
        assert!(parse_ipv4("1.2.3").is_err());
        assert!(parse_ipv4("256.2.3.4").is_err());
        assert!(parse_ipv4("١.2.3.4").is_err());
    }

    #[test]
    fn v6() {
        let a = parse_ip("::ffff:1.2.3.4").unwrap();
        assert_eq!(format_ip_compressed(&a), "::ffff:1.2.3.4");
        assert_eq!(
            format_ip_exploded(&a),
            "0000:0000:0000:0000:0000:ffff:1.2.3.4"
        );
        let a = parse_ip("fe80::1%eth0").unwrap();
        assert_eq!(format_ip_compressed(&a), "fe80::1%eth0");
        assert!(format_ip_exploded_checked(&a).is_err());
        let a = parse_ip("1:0:0:2:0:0:0:3").unwrap();
        assert_eq!(format_ip_compressed(&a), "1:0:0:2::3");
        let a = parse_ip("1:0:0:2:0:0:3:4").unwrap();
        assert_eq!(format_ip_compressed(&a), "1::2:0:0:3:4");
        assert_eq!(format_ip_compressed(&parse_ip("::").unwrap()), "::");
        assert_eq!(format_ip_compressed(&parse_ip("1::").unwrap()), "1::");
        assert_eq!(
            format_ip_compressed(&parse_ip("1:0:2:3:4:5:6:7").unwrap()),
            "1:0:2:3:4:5:6:7"
        );
    }

    #[test]
    fn interfaces() {
        let i = parse_ip_interface("1.2.3.4/0.0.0.255").unwrap();
        assert_eq!(format_interface_compressed(&i), "1.2.3.4/24");
        let i = parse_ip_interface("::ffff:1.2.3.4/64").unwrap();
        assert_eq!(
            format_interface_exploded(&i),
            "0000:0000:0000:0000:0000:ffff:1.2.3.4"
        );
        let i = parse_ip_interface("fe80::1%eth0/64").unwrap();
        assert_eq!(format_interface_compressed(&i), "fe80::1%eth0/64");
        assert_eq!(
            format_interface_exploded(&i),
            "fe80:0000:0000:0000:0000:0000:0000:0001/64"
        );
        assert!(parse_ip_interface("1.2.3.4/33").is_err());
        assert!(parse_ip_interface("1.2.3.4/255.0.255.0").is_err());
        assert!(parse_ip_interface("::1/129").is_err());
        assert!(parse_ip_interface("::1/ffff::").is_err());
    }
}
