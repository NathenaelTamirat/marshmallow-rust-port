//! Proleptic Gregorian calendar arithmetic, ported from CPython's `datetime`
//! (`_ymd2ord`, `_ord2ymd`, `_days_in_month`, `_isoweek1monday`, …).

pub const MINYEAR: i64 = 1;
pub const MAXYEAR: i64 = 9999;

const DAYS_IN_MONTH: [i64; 13] = [-1, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const DAYS_BEFORE_MONTH: [i64; 13] = [-1, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

pub fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub fn days_before_year(year: i64) -> i64 {
    let y = year - 1;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400)
}

/// month in 1..=12
pub fn days_in_month(year: i64, month: i64) -> i64 {
    if month == 2 && is_leap(year) {
        29
    } else {
        DAYS_IN_MONTH[month as usize]
    }
}

pub fn days_before_month(year: i64, month: i64) -> i64 {
    DAYS_BEFORE_MONTH[month as usize] + i64::from(month > 2 && is_leap(year))
}

/// `_ymd2ord`: 0001-01-01 is day 1. Month must be 1..=12 (day unchecked).
pub fn ymd_to_ord(year: i64, month: i64, day: i64) -> i64 {
    days_before_year(year) + days_before_month(year, month) + day
}

const DI400Y: i64 = 146097;
const DI100Y: i64 = 36524;
const DI4Y: i64 = 1461;

/// `_ord2ymd` (works for any i64 ordinal, also outside 1..=9999 years).
pub fn ord_to_ymd(n: i64) -> (i64, i64, i64) {
    let mut n = n - 1;
    let n400 = n.div_euclid(DI400Y);
    n = n.rem_euclid(DI400Y);
    let mut year = n400 * 400 + 1;
    let n100 = n / DI100Y;
    n %= DI100Y;
    let n4 = n / DI4Y;
    n %= DI4Y;
    let n1 = n / 365;
    n %= 365;
    year += n100 * 100 + n4 * 4 + n1;
    if n1 == 4 || n100 == 4 {
        return (year - 1, 12, 31);
    }
    let leapyear = n1 == 3 && (n4 != 24 || n100 == 3);
    let mut month = (n + 50) >> 5;
    let mut preceding = DAYS_BEFORE_MONTH[month as usize] + i64::from(month > 2 && leapyear);
    if preceding > n {
        month -= 1;
        preceding -= DAYS_IN_MONTH[month as usize] + i64::from(month == 2 && leapyear);
    }
    n -= preceding;
    (year, month, n + 1)
}

/// Monday == 0.
pub fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (ymd_to_ord(year, month, day) + 6).rem_euclid(7)
}

/// `_isoweek1monday`.
pub fn iso_week1_monday(year: i64) -> i64 {
    const THURSDAY: i64 = 3;
    let firstday = ymd_to_ord(year, 1, 1);
    let firstweekday = (firstday + 6).rem_euclid(7);
    let mut week1monday = firstday - firstweekday;
    if firstweekday > THURSDAY {
        week1monday += 7;
    }
    week1monday
}

/// `date.isocalendar()` → (iso_year, week, weekday 1..=7).
pub fn iso_calendar(year: i64, month: i64, day: i64) -> (i64, i64, i64) {
    let mut y = year;
    let ord = ymd_to_ord(year, month, day);
    let mut week1monday = iso_week1_monday(y);
    let today = ord;
    let mut d = today - week1monday;
    let mut week = d.div_euclid(7);
    let wd = d.rem_euclid(7);
    if week < 0 {
        y -= 1;
        week1monday = iso_week1_monday(y);
        d = today - week1monday;
        week = d.div_euclid(7);
        let _ = d.rem_euclid(7);
    } else if week >= 52 && today >= iso_week1_monday(y + 1) {
        y += 1;
        week = 0;
    }
    (y, week + 1, wd + 1)
}

/// `datetime.date(year, month, day)` argument validation (ValueError on failure).
pub fn check_date(year: i64, month: i64, day: i64) -> Result<(), String> {
    if !(MINYEAR..=MAXYEAR).contains(&year) {
        return Err(format!("year {} is out of range", year));
    }
    if !(1..=12).contains(&month) {
        return Err("month must be in 1..12".into());
    }
    let dim = days_in_month(year, month);
    if day < 1 || day > dim {
        return Err("day is out of range for month".into());
    }
    Ok(())
}

/// `datetime.time(...)` argument validation.
pub fn check_time(hour: i64, minute: i64, second: i64, microsecond: i64) -> Result<(), String> {
    if !(0..=23).contains(&hour) {
        return Err("hour must be in 0..23".into());
    }
    if !(0..=59).contains(&minute) {
        return Err("minute must be in 0..59".into());
    }
    if !(0..=59).contains(&second) {
        return Err("second must be in 0..59".into());
    }
    if !(0..=999_999).contains(&microsecond) {
        return Err("microsecond must be in 0..999999".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for ord in [1i64, 59, 60, 365, 366, 730_000, 3_652_059] {
            let (y, m, d) = ord_to_ymd(ord);
            assert_eq!(ymd_to_ord(y, m, d), ord);
        }
        assert_eq!(ord_to_ymd(1), (1, 1, 1));
        assert_eq!(ord_to_ymd(3_652_059), (9999, 12, 31));
        assert_eq!(ord_to_ymd(3_652_060), (10000, 1, 1));
        assert_eq!(iso_calendar(2019, 12, 30), (2020, 1, 1));
        assert_eq!(iso_calendar(2021, 1, 3), (2020, 53, 7));
    }
}
