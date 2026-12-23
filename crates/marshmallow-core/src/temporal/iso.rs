//! Port of the ISO 8601 parsers/formatters of CPython 3.12 `Modules/_datetimemodule.c`
//! (`_sanitize_isoformat_str`, `_find_isoformat_datetime_separator`,
//! `parse_isoformat_date`, `parse_hh_mm_ss_ff`, `parse_isoformat_time`,
//! `tzinfo_from_isoformat_results`, `format_utcoffset`).
//!
//! The C code works on the UTF-8 encoding of the argument (lengths are *byte* lengths)
//! and relies on the trailing NUL terminator; an embedded NUL behaves like the end of
//! the string in some checks. Both are reproduced via [`at`], which yields 0 past the end.

use super::civil;
use super::{Date, DateTime, TemporalError, Time, TimeTz, UtcOffset};

type R<T> = Result<T, TemporalError>;

fn invalid(s: &str) -> TemporalError {
    TemporalError::Value(format!("Invalid isoformat string: {:?}", s))
}

#[inline]
fn at(b: &[u8], i: usize) -> u8 {
    if i < b.len() {
        b[i]
    } else {
        0
    }
}

#[inline]
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

/// `parse_digits`: returns the new position or `None`.
fn parse_digits(b: &[u8], mut p: usize, var: &mut i64, n: usize) -> Option<usize> {
    for _ in 0..n {
        let c = at(b, p);
        p += 1;
        let tmp = c.wrapping_sub(b'0');
        if tmp > 9 {
            return None;
        }
        *var = *var * 10 + tmp as i64;
    }
    Some(p)
}

/// `iso_to_ymd`. Returns 0 on success or the C error code.
fn iso_to_ymd(iso_year: i64, iso_week: i64, iso_day: i64) -> Result<(i64, i64, i64), i32> {
    if !(civil::MINYEAR..=civil::MAXYEAR).contains(&iso_year) {
        return Err(-4);
    }
    if iso_week <= 0 || iso_week >= 53 {
        let mut out_of_range = true;
        if iso_week == 53 {
            let first_weekday = civil::ymd_to_ord(iso_year, 1, 1) % 7;
            if first_weekday == 4 || (first_weekday == 3 && civil::is_leap(iso_year)) {
                out_of_range = false;
            }
        }
        if out_of_range {
            return Err(-2);
        }
    }
    if iso_day <= 0 || iso_day >= 8 {
        return Err(-3);
    }
    let day_1 = civil::iso_week1_monday(iso_year);
    let day_offset = (iso_week - 1) * 7 + iso_day - 1;
    Ok(civil::ord_to_ymd(day_1 + day_offset))
}

/// `parse_isoformat_date(dtstr, len, ...)`; `len` only matters for week dates.
fn parse_isoformat_date(b: &[u8], len: usize) -> Result<(i64, i64, i64), i32> {
    let mut year = 0;
    let mut p = parse_digits(b, 0, &mut year, 4).ok_or(-1)?;
    let uses_separator = at(b, p) == b'-';
    if uses_separator {
        p += 1;
    }
    if at(b, p) == b'W' {
        p += 1;
        let mut iso_week = 0;
        let mut iso_day = 0;
        p = parse_digits(b, p, &mut iso_week, 2).ok_or(-3)?;
        if p < len {
            if uses_separator {
                let c = at(b, p);
                p += 1;
                if c != b'-' {
                    return Err(-2);
                }
            }
            parse_digits(b, p, &mut iso_day, 1).ok_or(-4)?;
        } else {
            iso_day = 1;
        }
        return iso_to_ymd(year, iso_week, iso_day).map_err(|rv| -3 + rv);
    }
    let mut month = 0;
    p = parse_digits(b, p, &mut month, 2).ok_or(-1)?;
    if uses_separator {
        let c = at(b, p);
        p += 1;
        if c != b'-' {
            return Err(-2);
        }
    }
    let mut day = 0;
    parse_digits(b, p, &mut day, 2).ok_or(-1)?;
    Ok((year, month, day))
}

struct Hms {
    rv: i32,
    h: i64,
    m: i64,
    s: i64,
    us: i64,
}

/// `parse_hh_mm_ss_ff(tstr, tstr_end, ...)`: `Ok(rv)` with rv 0 (end of string) or 1.
fn parse_hh_mm_ss_ff(b: &[u8], start: usize, p_end: usize) -> Result<Hms, i32> {
    let mut vals = [0i64; 3];
    let mut p = start;
    let mut has_separator = true;
    let mut i = 0;
    while i < 3 {
        p = parse_digits(b, p, &mut vals[i], 2).ok_or(-3)?;
        let c = at(b, p);
        p += 1;
        if i == 0 {
            has_separator = c == b':';
        }
        if p >= p_end {
            return Ok(Hms {
                rv: i32::from(c != 0),
                h: vals[0],
                m: vals[1],
                s: vals[2],
                us: 0,
            });
        } else if has_separator && c == b':' {
            i += 1;
            continue;
        } else if c == b'.' || c == b',' {
            break;
        } else if !has_separator {
            p -= 1;
        } else {
            return Err(-4);
        }
        i += 1;
    }
    let len_remains = p_end - p;
    let to_parse = len_remains.min(6);
    let mut us = 0;
    p = parse_digits(b, p, &mut us, to_parse).ok_or(-3)?;
    const CORRECTION: [i64; 5] = [100000, 10000, 1000, 100, 10];
    if to_parse < 6 {
        if to_parse == 0 {
            // Unreachable for valid C inputs (see module docs); be conservative.
            return Err(-3);
        }
        us *= CORRECTION[to_parse - 1];
    }
    while is_digit(at(b, p)) {
        p += 1;
    }
    Ok(Hms {
        rv: i32::from(at(b, p) != 0),
        h: vals[0],
        m: vals[1],
        s: vals[2],
        us,
    })
}

struct TimeParse {
    rv: i32,
    h: i64,
    m: i64,
    s: i64,
    us: i64,
    tzoffset: i64,
    tzus: i64,
}

/// `parse_isoformat_time(dtstr, dtlen, ...)`; `start` is the offset of `dtstr` in `b`.
fn parse_isoformat_time(b: &[u8], start: usize, dtlen: usize) -> Result<TimeParse, i32> {
    let p_end = start + dtlen;
    let mut tzpos = start;
    loop {
        let c = at(b, tzpos);
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tzpos += 1;
        if tzpos >= p_end {
            break;
        }
    }
    let t = parse_hh_mm_ss_ff(b, start, tzpos)?;
    let mut out = TimeParse {
        rv: 0,
        h: t.h,
        m: t.m,
        s: t.s,
        us: t.us,
        tzoffset: 0,
        tzus: 0,
    };
    if tzpos == p_end {
        return if t.rv == 1 { Err(-5) } else { Ok(out) };
    }
    if at(b, tzpos) == b'Z' {
        if at(b, tzpos + 1) != 0 {
            return Err(-5);
        }
        out.rv = 1;
        return Ok(out);
    }
    let tzsign = if at(b, tzpos) == b'-' { -1 } else { 1 };
    tzpos += 1;
    match parse_hh_mm_ss_ff(b, tzpos, p_end) {
        Ok(tz) if tz.rv == 0 => {
            out.tzoffset = tzsign * (tz.h * 3600 + tz.m * 60 + tz.s);
            out.tzus = tzsign * tz.us;
            out.rv = 1;
            Ok(out)
        }
        _ => Err(-5),
    }
}

/// `tzinfo_from_isoformat_results`: `None` = naive.
fn tz_from_results(rv: i32, tzoffset: i64, tzus: i64) -> Result<Option<UtcOffset>, String> {
    if rv != 1 {
        return Ok(None);
    }
    if tzoffset == 0 {
        // CPython returns timezone.utc here, ignoring any microseconds.
        return Ok(Some(UtcOffset {
            total_microseconds: 0,
        }));
    }
    let total = tzoffset * 1_000_000 + tzus;
    check_offset(total)?;
    Ok(Some(UtcOffset {
        total_microseconds: total,
    }))
}

/// `new_timezone` range check: strictly between -24h and 24h.
pub(crate) fn check_offset(total_us: i64) -> Result<(), String> {
    const DAY: i64 = 86_400_000_000;
    if total_us <= -DAY || total_us >= DAY {
        return Err("offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24)".into());
    }
    Ok(())
}

/// `_find_isoformat_datetime_separator`; -1 for the C error return.
fn find_separator(b: &[u8], len: usize) -> isize {
    if len == 7 {
        return 7;
    }
    if at(b, 4) == b'-' {
        if at(b, 5) == b'W' {
            if len < 8 {
                return -1;
            }
            if len > 8 && at(b, 8) == b'-' {
                if len == 9 {
                    return -1;
                }
                if len > 10 && is_digit(at(b, 10)) {
                    return 8;
                }
                return 10;
            }
            8
        } else {
            10
        }
    } else if at(b, 4) == b'W' {
        let mut idx = 7;
        while idx < len {
            if !is_digit(at(b, idx)) {
                break;
            }
            idx += 1;
        }
        if idx < 9 {
            return idx as isize;
        }
        if idx % 2 == 0 {
            7
        } else {
            8
        }
    } else {
        8
    }
}

/// `_sanitize_isoformat_str`: CPython replaces a non-ASCII character in separator
/// position 7, 8 or 10 (the first one found) by `T` so the rest can be parsed as UTF-8.
fn sanitize(s: &str) -> Option<std::borrow::Cow<'_, str>> {
    let nchars = s.chars().count();
    if nchars < 7 {
        return None;
    }
    if s.is_ascii() {
        return Some(std::borrow::Cow::Borrowed(s));
    }
    let chars: Vec<char> = s.chars().collect();
    for pos in [7usize, 8, 10] {
        if pos > nchars {
            break;
        }
        if pos == nchars {
            continue; // reads the NUL terminator
        }
        if !chars[pos].is_ascii() {
            let mut out: String = chars[..pos].iter().collect();
            out.push('T');
            out.extend(chars[pos + 1..].iter());
            return Some(std::borrow::Cow::Owned(out));
        }
    }
    Some(std::borrow::Cow::Borrowed(s))
}

fn build_time(h: i64, m: i64, s: i64, us: i64) -> Time {
    Time {
        hour: h as u8,
        minute: m as u8,
        second: s as u8,
        microsecond: us as u32,
    }
}

pub fn parse_iso_datetime(s: &str) -> R<DateTime> {
    let clean = sanitize(s).ok_or_else(|| invalid(s))?;
    let b = clean.as_bytes();
    let len = b.len();
    let sep = find_separator(b, len);
    if sep < 0 {
        return Err(invalid(s));
    }
    let sep = sep as usize;
    let (y, mo, d) = parse_isoformat_date(b, sep).map_err(|_| invalid(s))?;
    let mut tp = TimeParse {
        rv: 0,
        h: 0,
        m: 0,
        s: 0,
        us: 0,
        tzoffset: 0,
        tzus: 0,
    };
    if len > sep {
        tp = parse_isoformat_time(b, sep + 1, len - sep - 1).map_err(|_| invalid(s))?;
    }
    let offset = tz_from_results(tp.rv, tp.tzoffset, tp.tzus).map_err(TemporalError::Value)?;
    civil::check_date(y, mo, d).map_err(TemporalError::Value)?;
    civil::check_time(tp.h, tp.m, tp.s, tp.us).map_err(TemporalError::Value)?;
    Ok(DateTime {
        date: Date {
            year: y as i32,
            month: mo as u8,
            day: d as u8,
        },
        time: build_time(tp.h, tp.m, tp.s, tp.us),
        offset,
        fold: 0,
    })
}

pub fn parse_iso_date(s: &str) -> R<Date> {
    let b = s.as_bytes();
    let len = b.len();
    if !(len == 7 || len == 8 || len == 10) {
        return Err(invalid(s));
    }
    let (y, m, d) = parse_isoformat_date(b, len).map_err(|_| invalid(s))?;
    civil::check_date(y, m, d).map_err(TemporalError::Value)?;
    Ok(Date {
        year: y as i32,
        month: m as u8,
        day: d as u8,
    })
}

pub fn parse_iso_time(s: &str) -> R<TimeTz> {
    let b = s.as_bytes();
    let (start, len) = if at(b, 0) == b'T' {
        (1, b.len() - 1)
    } else {
        (0, b.len())
    };
    let tp = parse_isoformat_time(b, start, len).map_err(|_| invalid(s))?;
    let offset = tz_from_results(tp.rv, tp.tzoffset, tp.tzus).map_err(TemporalError::Value)?;
    civil::check_time(tp.h, tp.m, tp.s, tp.us).map_err(TemporalError::Value)?;
    Ok(TimeTz {
        time: build_time(tp.h, tp.m, tp.s, tp.us),
        offset,
        fold: 0,
    })
}

/// `format_utcoffset(buf, sep, tzinfo, tzinfoarg)`.
pub(crate) fn format_offset(off: &UtcOffset, sep: &str) -> String {
    let total = off.total_microseconds;
    let (sign, abs) = if total < 0 {
        ('-', -(total as i128))
    } else {
        ('+', total as i128)
    };
    let us = abs % 1_000_000;
    let secs = abs / 1_000_000;
    let seconds = secs % 60;
    let minutes = (secs / 60) % 60;
    let hours = secs / 3600;
    if us != 0 {
        format!("{sign}{hours:02}{sep}{minutes:02}{sep}{seconds:02}.{us:06}")
    } else if seconds != 0 {
        format!("{sign}{hours:02}{sep}{minutes:02}{sep}{seconds:02}")
    } else {
        format!("{sign}{hours:02}{sep}{minutes:02}")
    }
}

fn push_time(out: &mut String, t: &Time) {
    use std::fmt::Write;
    let _ = write!(out, "{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
    if t.microsecond != 0 {
        let _ = write!(out, ".{:06}", t.microsecond);
    }
}

pub fn format_iso_date(d: &Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

pub fn format_iso_datetime(dt: &DateTime) -> String {
    let mut out = format_iso_date(&dt.date);
    out.push('T');
    push_time(&mut out, &dt.time);
    if let Some(off) = &dt.offset {
        out.push_str(&format_offset(off, ":"));
    }
    out
}

pub fn format_iso_time(t: &TimeTz) -> String {
    let mut out = String::with_capacity(21);
    push_time(&mut out, &t.time);
    if let Some(off) = &t.offset {
        out.push_str(&format_offset(off, ":"));
    }
    out
}
