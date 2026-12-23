//! `marshmallow.utils.timestamp` / `from_timestamp` with CPython 3.12 numerics:
//! `datetime.timestamp()` for aware values is `(self - EPOCH).total_seconds()`, i.e. the
//! exact integer number of microseconds true-divided by 10**6 (correctly rounded,
//! `long_true_divide`); `datetime.fromtimestamp(t, UTC)` goes through
//! `_PyTime_ObjectToTimeval(..., _PyTime_ROUND_HALF_EVEN)` and `gmtime_r`.

use super::civil;
use super::{Date, DateTime, TemporalError, Time};

const EPOCH_ORD: i64 = 719_163; // date(1970, 1, 1).toordinal()

/// Correctly rounded (half-even) `a / b` for integers, like CPython's int true division.
pub(crate) fn int_true_divide(a: i128, b: i128) -> f64 {
    debug_assert!(b > 0);
    if a == 0 {
        return 0.0;
    }
    let neg = a < 0;
    let ua = a.unsigned_abs();
    let ub = b as u128;
    let mag = if ua < (1u128 << 53) && ub < (1u128 << 53) {
        ua as f64 / ub as f64
    } else {
        // Scale so the integer quotient has well over 54 significant bits.
        let lz = ua.leading_zeros() as i32;
        let s = (lz - 1).max(0); // keep a << s below 2^127
        let num = ua << s;
        let q = num / ub;
        let r = num % ub;
        let nb = 128 - q.leading_zeros() as i32;
        if nb <= 53 {
            // Not enough bits (only for tiny a); fall back on exact f64 ops.
            (q as f64 + (r as f64) / (ub as f64)) * 2f64.powi(-s)
        } else {
            let sh = nb - 53;
            let mut mant = q >> sh;
            let rem = q & ((1u128 << sh) - 1);
            let half = 1u128 << (sh - 1);
            let up = rem > half || (rem == half && (r != 0 || mant & 1 == 1));
            if up {
                mant += 1;
            }
            (mant as f64) * 2f64.powi(sh - s)
        }
    };
    if neg {
        -mag
    } else {
        mag
    }
}

fn total_microseconds_since_epoch(dt: &DateTime) -> i128 {
    let d = &dt.date;
    let days = civil::ymd_to_ord(d.year as i64, d.month as i64, d.day as i64) - EPOCH_ORD;
    let secs = dt.time.hour as i128 * 3600 + dt.time.minute as i128 * 60 + dt.time.second as i128;
    let off = dt.offset.map_or(0, |o| o.total_microseconds as i128);
    days as i128 * 86_400_000_000 + secs * 1_000_000 + dt.time.microsecond as i128 - off
}

/// `marshmallow.utils.timestamp(dt)`.
pub fn timestamp(dt: &DateTime) -> f64 {
    int_true_divide(total_microseconds_since_epoch(dt), 1_000_000)
}

/// `_PyTime_RoundHalfEven`.
fn round_half_even(x: f64) -> f64 {
    let rounded = x.round();
    if (x - rounded).abs() == 0.5 {
        2.0 * (x / 2.0).round()
    } else {
        rounded
    }
}

/// `datetime.fromtimestamp(value, tz=UTC).replace(tzinfo=None)`.
pub fn from_timestamp(value: f64) -> Result<DateTime, TemporalError> {
    if value.is_nan() {
        return Err(TemporalError::Value(
            "Invalid value NaN (not a number)".into(),
        ));
    }
    // _PyTime_DoubleToDenominator(d, &sec, &us, 1e6, HALF_EVEN)
    let mut intpart = value.trunc();
    let mut floatpart = value - intpart; // modf: exact
    floatpart *= 1e6;
    floatpart = round_half_even(floatpart);
    if floatpart >= 1e6 {
        floatpart -= 1e6;
        intpart += 1.0;
    } else if floatpart < 0.0 {
        floatpart += 1e6;
        intpart -= 1.0;
    }
    // time_t range check: -2**63 <= intpart < 2**63
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&intpart) {
        return Err(TemporalError::Overflow(
            "timestamp out of range for platform time_t".into(),
        ));
    }
    let timet = intpart as i64;
    let us = floatpart as i64;
    // gmtime_r: fails (EOVERFLOW → OSError) when tm_year = year - 1900 does not fit a C int.
    let days = timet.div_euclid(86_400);
    let rem = timet.rem_euclid(86_400);
    let (year, month, day) = civil::ord_to_ymd(days + EPOCH_ORD);
    let tm_year = year - 1900;
    if tm_year > i32::MAX as i64 || tm_year < i32::MIN as i64 {
        return Err(TemporalError::Os(
            "[Errno 84] Value too large to be stored in data type".into(),
        ));
    }
    // year = tm.tm_year + 1900 in C int arithmetic (wraps), then range-checked.
    let cyear = (tm_year as i32).wrapping_add(1900) as i64;
    if !(civil::MINYEAR..=civil::MAXYEAR).contains(&cyear) {
        return Err(TemporalError::Value(format!(
            "year {} is out of range",
            cyear
        )));
    }
    Ok(DateTime {
        date: Date {
            year: cyear as i32,
            month: month as u8,
            day: day as u8,
        },
        time: Time {
            hour: (rem / 3600) as u8,
            minute: ((rem / 60) % 60) as u8,
            second: (rem % 60) as u8,
            microsecond: us as u32,
        },
        offset: None,
        fold: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division() {
        assert_eq!(int_true_divide(1, 1_000_000), 1e-6);
        assert_eq!(
            int_true_divide(253_402_300_799_999_999, 1_000_000),
            253402300800.0
        );
        assert_eq!(int_true_divide(-1, 1_000_000), -1e-6);
    }

    #[test]
    fn fromts() {
        let dt = from_timestamp(0.0).unwrap();
        assert_eq!((dt.date.year, dt.date.month, dt.date.day), (1970, 1, 1));
        assert!(matches!(
            from_timestamp(253402300800.0),
            Err(TemporalError::Value(_))
        ));
        assert!(matches!(from_timestamp(1e17), Err(TemporalError::Os(_))));
        assert!(matches!(
            from_timestamp(1e20),
            Err(TemporalError::Overflow(_))
        ));
        assert!(matches!(
            from_timestamp(f64::NAN),
            Err(TemporalError::Value(_))
        ));
        assert!(matches!(
            from_timestamp(6.776803619167679e16),
            Err(TemporalError::Value(_))
        ));
        assert!(matches!(
            from_timestamp(6.77680361916768e16),
            Err(TemporalError::Os(_))
        ));
    }
}
