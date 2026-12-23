//! `datetime.strptime` (port of CPython 3.12 `_strptime._strptime` /
//! `_strptime_datetime` for the C locale) and `datetime.strftime` for the
//! platform-independent subset of directives.
//!
//! strptime: the regex CPython builds (`TimeRE.pattern`) is reproduced textually and
//! then translated to the Rust `regex` crate, whose leftmost-first semantics (with
//! captures) are the same as the backtracking `re.match` for these patterns. All
//! Unicode-sensitive atoms use CPython's own tables (`\d` = Unicode decimal digits,
//! `\s` = `str.isspace`, IGNORECASE literal matching = `_sre` simple lower-casing plus
//! `re._casefix` extras).

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{Mutex, OnceLock};

use regex::{Regex, RegexBuilder};

use super::civil;
use super::iso::{check_offset, format_offset};
use super::{Date, DateTime, TemporalError, Time, UtcOffset};
use crate::generated::{PY_CASEFIX, PY_DECIMAL, PY_ISCASED, PY_SPACE, PY_TOLOWER};
use crate::number::parse_int;
use crate::pyunicode::is_space;

type R<T> = Result<T, TemporalError>;

fn val(msg: impl Into<String>) -> TemporalError {
    TemporalError::Value(msg.into())
}

// ------------------------------------------------------------------ case folding

fn tolower(c: u32) -> u32 {
    match PY_TOLOWER.binary_search_by_key(&c, |&(a, _)| a) {
        Ok(i) => PY_TOLOWER[i].1,
        Err(_) => c,
    }
}

fn iscased(c: u32) -> bool {
    let idx = PY_ISCASED.partition_point(|&(first, _)| first <= c);
    idx > 0 && c <= PY_ISCASED[idx - 1].1
}

/// lower → all code points whose `tolower` is that value.
fn inverse_lower() -> &'static HashMap<u32, Vec<u32>> {
    static M: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();
    M.get_or_init(|| {
        let mut m: HashMap<u32, Vec<u32>> = HashMap::new();
        for &(c, lo) in PY_TOLOWER {
            m.entry(lo).or_default().push(c);
        }
        m
    })
}

/// Set of code points an IGNORECASE literal `c` matches.
fn ignorecase_set(c: char) -> Vec<u32> {
    let c = c as u32;
    if !iscased(c) {
        return vec![c];
    }
    let lo = tolower(c);
    let mut want = vec![lo];
    for &(k, v) in PY_CASEFIX {
        if k == lo {
            want.push(v);
        }
    }
    let mut out = Vec::new();
    for w in want {
        // x with tolower(x) == w: w itself (if tolower(w) == w) plus inverse entries.
        if tolower(w) == w {
            out.push(w);
        }
        if let Some(v) = inverse_lower().get(&w) {
            out.extend(v.iter().copied());
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn class_of(cps: &[u32]) -> String {
    let mut s = String::from("[");
    for &c in cps {
        let _ = write!(s, "\\x{{{:X}}}", c);
    }
    s.push(']');
    s
}

fn ranges_class(r: impl Iterator<Item = (u32, u32)>) -> String {
    let mut s = String::from("[");
    for (a, b) in r {
        if a == b {
            let _ = write!(s, "\\x{{{:X}}}", a);
        } else {
            let _ = write!(s, "\\x{{{:X}}}-\\x{{{:X}}}", a, b);
        }
    }
    s.push(']');
    s
}

fn digit_class() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| ranges_class(PY_DECIMAL.iter().map(|&(a, b, _)| (a, b))))
}

fn space_class() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let mut v: Vec<(u32, u32)> = Vec::new();
        for &c in PY_SPACE {
            match v.last_mut() {
                Some(last) if last.1 + 1 == c => last.1 = c,
                _ => v.push((c, c)),
            }
        }
        ranges_class(v.into_iter())
    })
}

// ------------------------------------------------------------------ TimeRE

const A_WEEKDAY: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const F_WEEKDAY: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const A_MONTH: [&str; 13] = [
    "", "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const F_MONTH: [&str; 13] = [
    "",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const AM_PM: [&str; 2] = ["am", "pm"];

/// `TimeRE` mapping for the C locale (values are Python regex source).
fn directive(key: &str) -> Option<&'static str> {
    Some(match key {
        "d" => r"(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])",
        "f" => r"(?P<f>[0-9]{1,6})",
        "H" => r"(?P<H>2[0-3]|[0-1]\d|\d)",
        "I" => r"(?P<I>1[0-2]|0[1-9]|[1-9]| [1-9])",
        "G" => r"(?P<G>\d\d\d\d)",
        "j" => r"(?P<j>36[0-6]|3[0-5]\d|[1-2]\d\d|0[1-9]\d|00[1-9]|[1-9]\d|0[1-9]|[1-9])",
        "m" => r"(?P<m>1[0-2]|0[1-9]|[1-9])",
        "M" => r"(?P<M>[0-5]\d|\d)",
        "S" => r"(?P<S>6[0-1]|[0-5]\d|\d)",
        "U" => r"(?P<U>5[0-3]|[0-4]\d|\d)",
        "w" => r"(?P<w>[0-6])",
        "u" => r"(?P<u>[1-7])",
        "V" => r"(?P<V>5[0-3]|0[1-9]|[1-4]\d|\d)",
        "y" => r"(?P<y>\d\d)",
        "Y" => r"(?P<Y>\d\d\d\d)",
        "z" => r"(?P<z>[+-]\d\d:?[0-5]\d(:?[0-5]\d(\.\d{1,6})?)?|(?-i:Z))",
        "A" => r"(?P<A>wednesday|thursday|saturday|tuesday|monday|friday|sunday)",
        "a" => r"(?P<a>mon|tue|wed|thu|fri|sat|sun)",
        "B" => {
            r"(?P<B>september|february|november|december|january|october|august|march|april|june|july|may)"
        }
        "b" => r"(?P<b>jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)",
        "p" => r"(?P<p>am|pm)",
        "%" => "%",
        "Od" => r"(?P<d>\d\d|\d| \d)",
        "Om" => r"(?P<m>\d\d|\d| \d)",
        "Oy" => r"(?P<y>\d\d|\d| \d)",
        "OH" => r"(?P<H>\d\d|\d| \d)",
        "OI" => r"(?P<I>\d\d|\d| \d)",
        "OM" => r"(?P<M>\d\d|\d| \d)",
        "OS" => r"(?P<S>\d\d|\d| \d)",
        "Ow" => r"(?P<w>\d)",
        "W" => r"(?P<W>5[0-3]|[0-4]\d|\d)",
        // TimeRE.pattern(LC_*) for the C locale.
        "X" => r"(?P<H>2[0-3]|[0-1]\d|\d):(?P<M>[0-5]\d|\d):(?P<S>6[0-1]|[0-5]\d|\d)",
        "x" => r"(?P<m>1[0-2]|0[1-9]|[1-9])/(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])/(?P<y>\d\d)",
        "c" => concat!(
            r"(?P<a>mon|tue|wed|thu|fri|sat|sun)\s+(?P<b>jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)",
            r"\s+(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])\s+(?P<H>2[0-3]|[0-1]\d|\d):(?P<M>[0-5]\d|\d)",
            r":(?P<S>6[0-1]|[0-5]\d|\d)\s+(?P<Y>\d\d\d\d)"
        ),
        _ => return None,
    })
}

enum PatErr {
    /// ValueError (bad directive).
    Bad(String),
    /// Something CPython does not raise ValueError for, or that depends on the host
    /// (e.g. `%Z` uses `time.tzname`).
    Unsupported(String),
}

/// `TimeRE.pattern(format)` → Python regex source.
fn python_pattern(format: &str) -> Result<String, PatErr> {
    // 1. escape regex specials
    let mut s1 = String::with_capacity(format.len() * 2);
    for ch in format.chars() {
        if "\\.^$*+?(){}[]|".contains(ch) {
            s1.push('\\');
        }
        s1.push(ch);
    }
    // 2. runs of whitespace → \s+
    let mut s2 = String::with_capacity(s1.len());
    let mut in_ws = false;
    for ch in s1.chars() {
        if is_space(ch) {
            if !in_ws {
                s2.push_str("\\s+");
                in_ws = true;
            }
        } else {
            in_ws = false;
            s2.push(ch);
        }
    }
    // 3. apostrophe
    let s3 = s2.replace('\'', "['\u{2bc}]");
    // 4. %(O?.) → directive regex
    let chars: Vec<char> = s3.chars().collect();
    let mut out = String::with_capacity(s3.len() * 4);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '%' && i + 1 < chars.len() {
            let key: String = if chars[i + 1] == 'O' && i + 2 < chars.len() {
                i += 3;
                format!("O{}", chars[i - 1])
            } else {
                i += 2;
                chars[i - 1].to_string()
            };
            if key == "Z" {
                return Err(PatErr::Unsupported(
                    "%Z depends on the host time zone names".into(),
                ));
            }
            match directive(&key) {
                Some(rx) => out.push_str(rx),
                None => {
                    let bad = if key == "\\" { "%".to_string() } else { key };
                    return Err(PatErr::Bad(format!(
                        "'{}' is a bad directive in format '{}'",
                        bad, format
                    )));
                }
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    Ok(out)
}

/// Translate the Python pattern (IGNORECASE) into Rust regex syntax.
fn translate(py: &str) -> Result<String, PatErr> {
    let chars: Vec<char> = py.chars().collect();
    let mut out = String::with_capacity(py.len() * 8);
    out.push_str(r"\A(?:");
    // stack of "case sensitive" flags for open groups
    let mut stack: Vec<bool> = Vec::new();
    let mut sensitive = false;
    let mut names: Vec<String> = Vec::new();
    let mut i = 0;
    let lit = |c: char, sensitive: bool| -> String {
        if sensitive {
            class_of(&[c as u32])
        } else {
            class_of(&ignorecase_set(c))
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let n = chars[i + 1];
                i += 2;
                match n {
                    'd' => out.push_str(digit_class()),
                    's' => out.push_str(space_class()),
                    _ => out.push_str(&lit(n, sensitive)),
                }
            }
            '[' => {
                // ASCII digit ranges / sign sets / the apostrophe class: no cased chars.
                let mut j = i + 1;
                let mut set: Vec<u32> = Vec::new();
                while chars[j] != ']' {
                    if j + 2 < chars.len() && chars[j + 1] == '-' && chars[j + 2] != ']' {
                        for x in chars[j] as u32..=chars[j + 2] as u32 {
                            set.push(x);
                        }
                        j += 3;
                    } else {
                        set.push(chars[j] as u32);
                        j += 1;
                    }
                }
                let mut full: Vec<u32> = Vec::new();
                for x in set {
                    if sensitive {
                        full.push(x);
                    } else {
                        full.extend(ignorecase_set(char::from_u32(x).expect("valid")));
                    }
                }
                full.sort_unstable();
                full.dedup();
                out.push_str(&class_of(&full));
                i = j + 1;
            }
            '(' => {
                if chars.get(i + 1) == Some(&'?') {
                    if chars.get(i + 2) == Some(&'P') {
                        // (?P<name>
                        let mut j = i + 4;
                        let mut name = String::new();
                        while chars[j] != '>' {
                            name.push(chars[j]);
                            j += 1;
                        }
                        if names.contains(&name) {
                            return Err(PatErr::Unsupported(format!(
                                "redefinition of group name {:?} (re.error in CPython)",
                                name
                            )));
                        }
                        let _ = write!(out, "(?P<{}>", name);
                        names.push(name);
                        stack.push(sensitive);
                        i = j + 1;
                    } else {
                        // (?-i:
                        debug_assert_eq!(&chars[i..i + 5].iter().collect::<String>(), "(?-i:");
                        out.push_str("(?:");
                        stack.push(sensitive);
                        sensitive = true;
                        i += 5;
                    }
                } else {
                    out.push('(');
                    stack.push(sensitive);
                    i += 1;
                }
            }
            ')' => {
                out.push(')');
                sensitive = stack.pop().unwrap_or(false);
                i += 1;
            }
            '|' | '?' | '+' | '*' => {
                out.push(c);
                i += 1;
            }
            '{' => {
                let mut j = i;
                while chars[j] != '}' {
                    out.push(chars[j]);
                    j += 1;
                }
                out.push('}');
                i = j + 1;
            }
            _ => {
                out.push_str(&lit(c, sensitive));
                i += 1;
            }
        }
    }
    out.push(')');
    Ok(out)
}

#[derive(Clone)]
enum Compiled {
    Ok(std::sync::Arc<Regex>),
    Bad(String),
    Unsupported(String),
}

fn compile(format: &str) -> Compiled {
    static CACHE: OnceLock<Mutex<HashMap<String, Compiled>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(c) = cache.lock().expect("cache").get(format) {
        return c.clone();
    }
    let compiled = match python_pattern(format).and_then(|p| translate(&p)) {
        Ok(rx) => match RegexBuilder::new(&rx).size_limit(64 << 20).build() {
            Ok(r) => Compiled::Ok(std::sync::Arc::new(r)),
            Err(e) => Compiled::Unsupported(format!("cannot compile translated pattern: {}", e)),
        },
        Err(PatErr::Bad(m)) => Compiled::Bad(m),
        Err(PatErr::Unsupported(m)) => Compiled::Unsupported(m),
    };
    let mut guard = cache.lock().expect("cache");
    if guard.len() > 256 {
        guard.clear();
    }
    guard.insert(format.to_string(), compiled.clone());
    compiled
}

fn pyint(s: &str) -> R<i64> {
    match parse_int(s) {
        Ok(v) if v.unsigned_abs() < (1u128 << 62) => Ok(v as i64),
        _ => Err(val(format!(
            "invalid literal for int() with base 10: {:?}",
            s
        ))),
    }
}

fn date_ord(y: i64, m: i64, d: i64) -> R<i64> {
    civil::check_date(y, m, d).map_err(val)?;
    Ok(civil::ymd_to_ord(y, m, d))
}

fn from_ordinal(n: i64) -> R<(i64, i64, i64)> {
    if !(1..=3_652_059).contains(&n) {
        if n >= 1 {
            let (y, _, _) = civil::ord_to_ymd(n);
            return Err(val(format!("year {} is out of range", y)));
        }
        return Err(val("ordinal must be >= 1"));
    }
    Ok(civil::ord_to_ymd(n))
}

/// `datetime.date.fromisocalendar(year, week, day)`.
fn from_isocalendar(year: i64, week: i64, day: i64) -> R<(i64, i64, i64)> {
    if !(civil::MINYEAR..=civil::MAXYEAR).contains(&year) {
        return Err(val(format!("Year is out of range: {}", year)));
    }
    if !(0 < week && week < 53) {
        let mut out_of_range = true;
        if week == 53 {
            let first_weekday = civil::ymd_to_ord(year, 1, 1) % 7;
            if first_weekday == 4 || (first_weekday == 3 && civil::is_leap(year)) {
                out_of_range = false;
            }
        }
        if out_of_range {
            return Err(val(format!("Invalid week: {}", week)));
        }
    }
    if !(0 < day && day < 8) {
        return Err(val(format!("Invalid weekday: {} (range is [1, 7])", day)));
    }
    let day_1 = civil::iso_week1_monday(year);
    let ord = day_1 + (week - 1) * 7 + (day - 1);
    let (y, m, d) = civil::ord_to_ymd(ord);
    civil::check_date(y, m, d).map_err(val)?;
    Ok((y, m, d))
}

fn calc_julian_from_u_or_w(
    year: i64,
    week_of_year: i64,
    day_of_week: i64,
    week_starts_mon: bool,
) -> R<i64> {
    date_ord(year, 1, 1)?;
    let mut first_weekday = civil::weekday(year, 1, 1);
    let mut day_of_week = day_of_week;
    if !week_starts_mon {
        first_weekday = (first_weekday + 1) % 7;
        day_of_week = (day_of_week + 1) % 7;
    }
    let week_0_length = (7 - first_weekday) % 7;
    if week_of_year == 0 {
        Ok(1 + day_of_week - first_weekday)
    } else {
        let days_to_week = week_0_length + 7 * (week_of_year - 1);
        Ok(1 + days_to_week + day_of_week)
    }
}

/// `datetime.datetime.strptime(s, fmt)`.
pub fn strptime(data: &str, format: &str) -> R<DateTime> {
    let rx = match compile(format) {
        Compiled::Ok(r) => r,
        Compiled::Bad(m) => return Err(val(m)),
        Compiled::Unsupported(m) => return Err(TemporalError::Unsupported(m)),
    };
    let caps = rx.captures(data).ok_or_else(|| {
        val(format!(
            "time data {:?} does not match format {:?}",
            data, format
        ))
    })?;
    let end = caps.get(0).expect("group 0").end();
    if end != data.len() {
        return Err(val(format!("unconverted data remains: {}", &data[end..])));
    }

    let mut iso_year: Option<i64> = None;
    let mut year: Option<i64> = None;
    let mut month: i64 = 1;
    let mut day: i64 = 1;
    let (mut hour, mut minute, mut second, mut fraction) = (0i64, 0i64, 0i64, 0i64);
    let mut gmtoff: Option<i64> = None;
    let mut gmtoff_fraction: i64 = 0;
    let mut iso_week: Option<i64> = None;
    let mut week_of_year: Option<i64> = None;
    let mut week_of_year_start: Option<i64> = None;
    let mut weekday: Option<i64> = None;
    let mut julian: Option<i64> = None;

    for name in rx.capture_names().flatten() {
        let v = caps.name(name).map_or("", |m| m.as_str());
        match name {
            "y" => {
                let mut y = pyint(v)?;
                y += if y <= 68 { 2000 } else { 1900 };
                year = Some(y);
            }
            "Y" => year = Some(pyint(v)?),
            "G" => iso_year = Some(pyint(v)?),
            "m" => month = pyint(v)?,
            "B" => {
                let lo = v.to_lowercase();
                month = F_MONTH
                    .iter()
                    .position(|m| *m == lo)
                    .ok_or_else(|| val(format!("{:?} is not in list", lo)))?
                    as i64;
            }
            "b" => {
                let lo = v.to_lowercase();
                month = A_MONTH
                    .iter()
                    .position(|m| *m == lo)
                    .ok_or_else(|| val(format!("{:?} is not in list", lo)))?
                    as i64;
            }
            "d" => day = pyint(v)?,
            "H" => hour = pyint(v)?,
            "I" => {
                hour = pyint(v)?;
                let ampm = caps
                    .name("p")
                    .map_or(String::new(), |m| m.as_str().to_lowercase());
                if ampm.is_empty() || ampm == AM_PM[0] {
                    if hour == 12 {
                        hour = 0;
                    }
                } else if ampm == AM_PM[1] && hour != 12 {
                    hour += 12;
                }
            }
            "M" => minute = pyint(v)?,
            "S" => second = pyint(v)?,
            "f" => {
                let mut s = v.to_string();
                while s.chars().count() < 6 {
                    s.push('0');
                }
                fraction = pyint(&s)?;
            }
            "A" => {
                let lo = v.to_lowercase();
                weekday = Some(
                    F_WEEKDAY
                        .iter()
                        .position(|m| *m == lo)
                        .ok_or_else(|| val(format!("{:?} is not in list", lo)))?
                        as i64,
                );
            }
            "a" => {
                let lo = v.to_lowercase();
                weekday = Some(
                    A_WEEKDAY
                        .iter()
                        .position(|m| *m == lo)
                        .ok_or_else(|| val(format!("{:?} is not in list", lo)))?
                        as i64,
                );
            }
            "w" => {
                let w = pyint(v)?;
                weekday = Some(if w == 0 { 6 } else { w - 1 });
            }
            "u" => weekday = Some(pyint(v)? - 1),
            "j" => julian = Some(pyint(v)?),
            "U" | "W" => {
                week_of_year = Some(pyint(v)?);
                week_of_year_start = Some(if name == "U" { 6 } else { 0 });
            }
            "V" => iso_week = Some(pyint(v)?),
            "z" => {
                if v == "Z" {
                    gmtoff = Some(0);
                } else {
                    let orig = v;
                    let mut z: Vec<char> = v.chars().collect();
                    if z[3] == ':' {
                        z.remove(3);
                        if z.len() > 5 {
                            if z[5] != ':' {
                                return Err(val(format!("Inconsistent use of : in {}", orig)));
                            }
                            z.remove(5);
                        }
                    }
                    let sub = |a: usize, b: usize| -> String {
                        z.iter().skip(a).take(b.saturating_sub(a)).collect()
                    };
                    let hours = pyint(&sub(1, 3))?;
                    let minutes = pyint(&sub(3, 5))?;
                    let secs_s = sub(5, 7);
                    let seconds = if secs_s.is_empty() {
                        0
                    } else {
                        pyint(&secs_s)?
                    };
                    let mut off = hours * 3600 + minutes * 60 + seconds;
                    let mut rem: String = z.iter().skip(8).collect();
                    while rem.chars().count() < 6 {
                        rem.push('0');
                    }
                    let mut frac = pyint(&rem)?;
                    if z[0] == '-' {
                        off = -off;
                        frac = -frac;
                    }
                    gmtoff = Some(off);
                    gmtoff_fraction = frac;
                }
            }
            _ => {}
        }
    }

    if iso_year.is_some() {
        if julian.is_some() {
            return Err(val(
                "Day of the year directive '%j' is not compatible with ISO year directive '%G'. Use '%Y' instead.",
            ));
        } else if iso_week.is_none() || weekday.is_none() {
            return Err(val("ISO year directive '%G' must be used with the ISO week directive '%V' and a weekday directive ('%A', '%a', '%w', or '%u')."));
        }
    } else if iso_week.is_some() {
        if year.is_none() || weekday.is_none() {
            return Err(val("ISO week directive '%V' must be used with the ISO year directive '%G' and a weekday directive ('%A', '%a', '%w', or '%u')."));
        } else {
            return Err(val(
                "ISO week directive '%V' is incompatible with the year directive '%Y'. Use the ISO year '%G' instead.",
            ));
        }
    }

    let mut leap_year_fix = false;
    let mut year = match year {
        Some(y) => y,
        None => {
            if month == 2 && day == 29 {
                leap_year_fix = true;
                1904
            } else {
                1900
            }
        }
    };

    if julian.is_none() {
        if let Some(wd) = weekday {
            if let Some(woy) = week_of_year {
                let week_starts_mon = week_of_year_start == Some(0);
                julian = Some(calc_julian_from_u_or_w(year, woy, wd, week_starts_mon)?);
            } else if let (Some(iy), Some(iw)) = (iso_year, iso_week) {
                let (y, m, d) = from_isocalendar(iy, iw, wd + 1)?;
                year = y;
                month = m;
                day = d;
            }
            if let Some(j) = julian {
                if j <= 0 {
                    year -= 1;
                    let yday = if civil::is_leap(year) { 366 } else { 365 };
                    julian = Some(j + yday);
                }
            }
        }
    }

    match julian {
        None => {
            date_ord(year, month, day)?;
            date_ord(year, 1, 1)?;
        }
        Some(j) => {
            let base = date_ord(year, 1, 1)?;
            let (y, m, d) = from_ordinal(j - 1 + base)?;
            year = y;
            month = m;
            day = d;
        }
    }
    if leap_year_fix {
        year = 1900;
    }

    let offset = match gmtoff {
        None => None,
        Some(g) => {
            let total = g * 1_000_000 + gmtoff_fraction;
            check_offset(total).map_err(val)?;
            Some(UtcOffset {
                total_microseconds: total,
            })
        }
    };
    civil::check_date(year, month, day).map_err(val)?;
    civil::check_time(hour, minute, second, fraction).map_err(val)?;
    Ok(DateTime {
        date: Date {
            year: year as i32,
            month: month as u8,
            day: day as u8,
        },
        time: Time {
            hour: hour as u8,
            minute: minute as u8,
            second: second as u8,
            microsecond: fraction as u32,
        },
        offset,
        fold: 0,
    })
}

// ------------------------------------------------------------------ strftime

const DAY_ABBR: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAY_FULL: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MON_ABBR: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MON_FULL: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn unsupported(d: &str) -> TemporalError {
    TemporalError::Unsupported(format!(
        "strftime directive {} is platform/locale dependent",
        d
    ))
}

/// `dt.strftime(fmt)` for the platform-independent C-locale directives.
pub fn strftime(dt: &DateTime, fmt: &str) -> R<String> {
    if fmt.contains('\0') {
        return Err(TemporalError::Unsupported("embedded NUL in format".into()));
    }
    let y = dt.date.year as i64;
    let m = dt.date.month as i64;
    let d = dt.date.day as i64;
    let t = &dt.time;
    let wd = civil::weekday(y, m, d); // Monday == 0
    let yday = civil::ymd_to_ord(y, m, d) - civil::ymd_to_ord(y, 1, 1); // 0-based
    let sunday_wd = (wd + 1) % 7; // tm_wday
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut it = fmt.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(n) = it.next() else {
            return Err(unsupported("trailing %"));
        };
        match n {
            'a' => out.push_str(DAY_ABBR[wd as usize]),
            'A' => out.push_str(DAY_FULL[wd as usize]),
            'b' | 'h' => out.push_str(MON_ABBR[m as usize - 1]),
            'B' => out.push_str(MON_FULL[m as usize - 1]),
            'd' => {
                let _ = write!(out, "{:02}", d);
            }
            'e' => {
                let _ = write!(out, "{:2}", d);
            }
            'm' => {
                let _ = write!(out, "{:02}", m);
            }
            'H' => {
                let _ = write!(out, "{:02}", t.hour);
            }
            'k' => {
                let _ = write!(out, "{:2}", t.hour);
            }
            'I' | 'l' => {
                let h12 = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
                if n == 'I' {
                    let _ = write!(out, "{:02}", h12);
                } else {
                    let _ = write!(out, "{:2}", h12);
                }
            }
            'M' => {
                let _ = write!(out, "{:02}", t.minute);
            }
            'S' => {
                let _ = write!(out, "{:02}", t.second);
            }
            'p' => out.push_str(if t.hour < 12 { "AM" } else { "PM" }),
            'j' => {
                let _ = write!(out, "{:03}", yday + 1);
            }
            'y' => {
                let _ = write!(out, "{:02}", y % 100);
            }
            'Y' => {
                if y < 1000 {
                    return Err(unsupported("%Y (year < 1000)"));
                }
                let _ = write!(out, "{}", y);
            }
            'C' => {
                if y < 1000 {
                    return Err(unsupported("%C (year < 1000)"));
                }
                let _ = write!(out, "{:02}", y / 100);
            }
            'F' => {
                if y < 1000 {
                    return Err(unsupported("%F (year < 1000)"));
                }
                let _ = write!(out, "{}-{:02}-{:02}", y, m, d);
            }
            'D' => {
                let _ = write!(out, "{:02}/{:02}/{:02}", m, d, y % 100);
            }
            'T' => {
                let _ = write!(out, "{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
            }
            'R' => {
                let _ = write!(out, "{:02}:{:02}", t.hour, t.minute);
            }
            'r' => {
                let h12 = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
                let _ = write!(
                    out,
                    "{:02}:{:02}:{:02} {}",
                    h12,
                    t.minute,
                    t.second,
                    if t.hour < 12 { "AM" } else { "PM" }
                );
            }
            'w' => {
                let _ = write!(out, "{}", sunday_wd);
            }
            'u' => {
                let _ = write!(out, "{}", wd + 1);
            }
            'U' => {
                let _ = write!(out, "{:02}", (yday + 7 - sunday_wd) / 7);
            }
            'W' => {
                let _ = write!(out, "{:02}", (yday + 7 - wd) / 7);
            }
            'V' => {
                let (_, w, _) = civil::iso_calendar(y, m, d);
                let _ = write!(out, "{:02}", w);
            }
            'G' => {
                let (iy, _, _) = civil::iso_calendar(y, m, d);
                if iy < 1000 {
                    return Err(unsupported("%G (ISO year < 1000)"));
                }
                let _ = write!(out, "{}", iy);
            }
            'f' => {
                let _ = write!(out, "{:06}", t.microsecond);
            }
            'z' => {
                if let Some(off) = &dt.offset {
                    out.push_str(&format_offset(off, ""));
                }
            }
            ':' => {
                if it.peek() == Some(&'z') {
                    it.next();
                    if let Some(off) = &dt.offset {
                        out.push_str(&format_offset(off, ":"));
                    }
                } else {
                    return Err(unsupported("%:"));
                }
            }
            'Z' => {
                if dt.offset.is_some() {
                    return Err(unsupported("%Z (aware: depends on the tzinfo object)"));
                }
            }
            '%' => out.push('%'),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            other => return Err(unsupported(&format!("%{}", other))),
        }
    }
    Ok(out)
}
