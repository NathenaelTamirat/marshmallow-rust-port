//! `email.utils.format_datetime` / `email.utils.parsedate_to_datetime` (CPython 3.12),
//! including a faithful port of `email._parseaddr._parsedate_tz`.

use super::civil;
use super::iso::{check_offset, format_offset};
use super::{Date, DateTime, TemporalError, Time, UtcOffset};
use crate::number::parse_int;
use crate::pyunicode::is_space;

const DAYNAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHNAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `email.utils.format_datetime(dt)` (usegmt=False).
pub fn format_rfc822(dt: &DateTime) -> String {
    let d = &dt.date;
    let wd = civil::weekday(d.year as i64, d.month as i64, d.day as i64);
    let zone = match &dt.offset {
        None => "-0000".to_string(),
        Some(off) => format_offset(off, ""),
    };
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} {}",
        DAYNAMES[wd as usize],
        d.day,
        MONTHNAMES[d.month as usize - 1],
        d.year,
        dt.time.hour,
        dt.time.minute,
        dt.time.second,
        zone
    )
}

const PARSE_MONTHNAMES: [&str; 24] = [
    "jan",
    "feb",
    "mar",
    "apr",
    "may",
    "jun",
    "jul",
    "aug",
    "sep",
    "oct",
    "nov",
    "dec",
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
const PARSE_DAYNAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

fn timezone_table(tz: &str) -> Option<i64> {
    Some(match tz {
        "UT" | "UTC" | "GMT" | "Z" => 0,
        "AST" => -400,
        "ADT" => -300,
        "EST" => -500,
        "EDT" => -400,
        "CST" => -600,
        "CDT" => -500,
        "MST" => -700,
        "MDT" => -600,
        "PST" => -800,
        "PDT" => -700,
        _ => return None,
    })
}

/// A Python int as produced by `int(str)`: exact if it fits i128, else "huge".
#[derive(Clone, Copy, Debug)]
enum PyInt {
    Small(i128),
    Huge,
}

fn py_int(s: &str) -> Option<PyInt> {
    match parse_int(s) {
        Ok(v) => Some(PyInt::Small(v)),
        Err(true) => Some(PyInt::Huge),
        Err(false) => None,
    }
}

/// Python `str.isdigit()` on the first character.
fn first_isdigit(s: &str) -> bool {
    s.chars().next().is_some_and(crate::pyunicode::is_digit)
}

fn last_char(s: &str) -> Option<char> {
    s.chars().next_back()
}

fn drop_last(s: &str) -> &str {
    match s.char_indices().next_back() {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

struct Parsed {
    yy: PyInt,
    mm: i64,
    dd: PyInt,
    thh: PyInt,
    tmm: PyInt,
    tss: PyInt,
    /// `None` = naive; `Some(Small(seconds))` or `Some(Huge)`.
    tzoffset: Option<PyInt>,
}

/// `email._parseaddr._parsedate_tz`; `None` where it returns None.
fn parsedate_tz(data: &str) -> Option<Parsed> {
    if data.is_empty() {
        return None;
    }
    let mut data: Vec<String> = data
        .split(is_space)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    if data.is_empty() {
        return None;
    }
    if data[0].ends_with(',') || PARSE_DAYNAMES.contains(&data[0].to_lowercase().as_str()) {
        data.remove(0);
    } else if let Some(i) = data[0].rfind(',') {
        data[0] = data[0][i + 1..].to_string();
    }
    if data.len() == 3 {
        let stuff: Vec<String> = data[0].split('-').map(str::to_string).collect();
        if stuff.len() == 3 {
            let mut nd = stuff;
            nd.extend(data[1..].iter().cloned());
            data = nd;
        }
    }
    if data.len() == 4 {
        let s = data[3].clone();
        let mut i = s.find('+');
        if i.is_none() {
            i = s.find('-');
        }
        match i {
            Some(i) if i > 0 => {
                data.truncate(3);
                data.push(s[..i].to_string());
                data.push(s[i..].to_string());
            }
            _ => data.push(String::new()),
        }
    }
    if data.len() < 5 {
        return None;
    }
    data.truncate(5);
    let mut it = data.into_iter();
    let (mut dd, mut mm, mut yy, mut tm, mut tz) = (
        it.next().expect("5"),
        it.next().expect("5"),
        it.next().expect("5"),
        it.next().expect("5"),
        it.next().expect("5"),
    );
    if dd.is_empty() || mm.is_empty() || yy.is_empty() {
        return None;
    }
    mm = mm.to_lowercase();
    if !PARSE_MONTHNAMES.contains(&mm.as_str()) {
        let new_mm = dd.to_lowercase();
        dd = mm;
        mm = new_mm;
        if !PARSE_MONTHNAMES.contains(&mm.as_str()) {
            return None;
        }
    }
    let mut mnum = PARSE_MONTHNAMES
        .iter()
        .position(|m| *m == mm)
        .expect("member") as i64
        + 1;
    if mnum > 12 {
        mnum -= 12;
    }
    if last_char(&dd) == Some(',') {
        dd = drop_last(&dd).to_string();
    }
    if let Some(i) = yy.find(':') {
        if i > 0 {
            std::mem::swap(&mut yy, &mut tm);
        }
    }
    if last_char(&yy) == Some(',') {
        yy = drop_last(&yy).to_string();
        if yy.is_empty() {
            return None;
        }
    }
    if !first_isdigit(&yy) {
        std::mem::swap(&mut yy, &mut tz);
    }
    if last_char(&tm) == Some(',') {
        tm = drop_last(&tm).to_string();
    }
    let parts: Vec<&str> = tm.split(':').collect();
    let (thh, tmm, tss): (String, String, String);
    if parts.len() == 2 {
        thh = parts[0].into();
        tmm = parts[1].into();
        tss = "0".into();
    } else if parts.len() == 3 {
        thh = parts[0].into();
        tmm = parts[1].into();
        tss = parts[2].into();
    } else if parts.len() == 1 && parts[0].contains('.') {
        let p2: Vec<&str> = parts[0].split('.').collect();
        if p2.len() == 2 {
            thh = p2[0].into();
            tmm = p2[1].into();
            tss = "0".into();
        } else if p2.len() == 3 {
            thh = p2[0].into();
            tmm = p2[1].into();
            tss = p2[2].into();
        } else {
            return None;
        }
    } else {
        return None;
    }
    let yy_i = py_int(&yy)?;
    let dd_i = py_int(&dd)?;
    let thh_i = py_int(&thh)?;
    let tmm_i = py_int(&tmm)?;
    let tss_i = py_int(&tss)?;
    let yy_i = match yy_i {
        PyInt::Small(v) if v < 100 => PyInt::Small(if v > 68 { v + 1900 } else { v + 2000 }),
        other => other,
    };
    let tz = tz.to_uppercase();
    let mut tzoffset: Option<PyInt> = None;
    if let Some(v) = timezone_table(&tz) {
        tzoffset = Some(PyInt::Small(v as i128));
    } else {
        if let Some(v) = py_int(&tz) {
            tzoffset = Some(v);
        }
        if matches!(tzoffset, Some(PyInt::Small(0))) && tz.starts_with('-') {
            tzoffset = None;
        }
    }
    // Convert a timezone offset into seconds; -0500 -> -18000 (only if truthy).
    if let Some(PyInt::Small(v)) = tzoffset {
        if v != 0 {
            let (sign, a) = if v < 0 { (-1i128, -v) } else { (1, v) };
            let secs = (a / 100)
                .checked_mul(3600)
                .and_then(|x| x.checked_add((a % 100) * 60));
            tzoffset = Some(match secs {
                Some(x) => PyInt::Small(sign * x),
                None => PyInt::Huge,
            });
        }
    }
    Some(Parsed {
        yy: yy_i,
        mm: mnum,
        dd: dd_i,
        thh: thh_i,
        tmm: tmm_i,
        tss: tss_i,
        tzoffset,
    })
}

/// `email.utils.parsedate_to_datetime(s)`.
pub fn parse_rfc822(s: &str) -> Result<DateTime, TemporalError> {
    let p = parsedate_tz(s)
        .ok_or_else(|| TemporalError::Value(format!("Invalid date value or format \"{}\"", s)))?;
    // tzinfo=datetime.timezone(datetime.timedelta(seconds=tz)) is evaluated before the
    // datetime(...) call itself.
    let offset = match p.tzoffset {
        None => None,
        Some(PyInt::Huge) => {
            return Err(TemporalError::Overflow(
                "days=...; must have magnitude <= 999999999".into(),
            ))
        }
        Some(PyInt::Small(secs)) => {
            // timedelta(seconds=secs): |days| must be <= 999999999.
            let days = secs.div_euclid(86_400);
            if !(-999_999_999..=999_999_999).contains(&days) {
                return Err(TemporalError::Overflow(format!(
                    "days={}; must have magnitude <= 999999999",
                    days
                )));
            }
            if secs <= -86_400 || secs >= 86_400 {
                return Err(TemporalError::Value(
                    "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24)".into(),
                ));
            }
            let total = (secs * 1_000_000) as i64;
            check_offset(total).map_err(TemporalError::Value)?;
            Some(UtcOffset {
                total_microseconds: total,
            })
        }
    };
    // datetime(yy, mm, dd, thh, tmm, tss): C-int conversion first (OverflowError),
    // then range validation (ValueError).
    let mut vals = [0i64; 6];
    for (k, v) in [p.yy, PyInt::Small(p.mm as i128), p.dd, p.thh, p.tmm, p.tss]
        .into_iter()
        .enumerate()
    {
        match v {
            PyInt::Small(x) if x >= i32::MIN as i128 && x <= i32::MAX as i128 => vals[k] = x as i64,
            PyInt::Small(x) if x > 0 => {
                return Err(TemporalError::Overflow(
                    "signed integer is greater than maximum".into(),
                ))
            }
            PyInt::Small(_) => {
                return Err(TemporalError::Overflow(
                    "signed integer is less than minimum".into(),
                ))
            }
            PyInt::Huge => {
                return Err(TemporalError::Overflow(
                    "Python int too large to convert to C long".into(),
                ))
            }
        }
    }
    let [y, mo, d, h, mi, se] = vals;
    civil::check_date(y, mo, d).map_err(TemporalError::Value)?;
    civil::check_time(h, mi, se, 0).map_err(TemporalError::Value)?;
    Ok(DateTime {
        date: Date {
            year: y as i32,
            month: mo as u8,
            day: d as u8,
        },
        time: Time {
            hour: h as u8,
            minute: mi as u8,
            second: se as u8,
            microsecond: 0,
        },
        offset,
        fold: 0,
    })
}
