//! Temporal primitives. Reference: CPython 3.12 `datetime` (C `_datetimemodule.c`),
//! `email.utils` (`format_datetime`, `parsedate_to_datetime`, `_parseaddr._parsedate_tz`),
//! `_strptime` (C locale), and `marshmallow.utils.{timestamp, from_timestamp, ...}`.
//!
//! CONTRACT: the type and function signatures in this file are fixed; implementations
//! must match CPython 3.12 behaviour exactly (accept exactly what CPython accepts,
//! reject exactly what it rejects, produce byte-identical text).

/// Proleptic Gregorian date, year in 1..=9999 (Python `date.min`..`date.max`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// Wall-clock time without zone. `microsecond` in 0..=999_999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub microsecond: u32,
}

/// A fixed UTC offset, as produced by `tzinfo.utcoffset()`. Python requires
/// `-timedelta(hours=24) < offset < timedelta(hours=24)`; sub-minute and microsecond
/// components are allowed. Stored as total microseconds (sign included).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UtcOffset {
    pub total_microseconds: i64,
}

/// `datetime.datetime` value. `offset == None` means naive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateTime {
    pub date: Date,
    pub time: Time,
    pub offset: Option<UtcOffset>,
    pub fold: u8,
}

/// `datetime.time` value with optional offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimeTz {
    pub time: Time,
    pub offset: Option<UtcOffset>,
    pub fold: u8,
}

/// Failure of a parse. Mirrors the exception class CPython would raise so callers can
/// map it to marshmallow's caught exception set `(TypeError, AttributeError, ValueError, OverflowError)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemporalError {
    /// CPython raises `ValueError`.
    Value(String),
    /// CPython raises `OverflowError`.
    Overflow(String),
    /// CPython raises `OSError` (only from timestamp conversion).
    Os(String),
    /// The format contains a directive this implementation does not reproduce
    /// (e.g. locale-dependent `%c`). Callers must fall back to the host runtime.
    Unsupported(String),
}

pub type TResult<T> = Result<T, TemporalError>;

mod civil;
mod iso;
mod rfc822;
mod strtime;
mod ts;

pub use civil::{iso_calendar, weekday};

impl std::fmt::Display for TemporalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TemporalError::Value(m)
            | TemporalError::Overflow(m)
            | TemporalError::Os(m)
            | TemporalError::Unsupported(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for TemporalError {}

// ---------------------------------------------------------------- ISO 8601
/// `datetime.datetime.fromisoformat(s)` (CPython 3.12 grammar, incl. `Z`, basic format,
/// week dates `2025-W01-1`, ordinal not supported (as CPython), fractional seconds of
/// 1-6+ digits, `,` decimal separator, offsets with seconds/microseconds,
/// `24:00` handling as in 3.12).
pub fn parse_iso_datetime(s: &str) -> TResult<DateTime> {
    iso::parse_iso_datetime(s)
}
/// `datetime.date.fromisoformat(s)`.
pub fn parse_iso_date(s: &str) -> TResult<Date> {
    iso::parse_iso_date(s)
}
/// `datetime.time.fromisoformat(s)`.
pub fn parse_iso_time(s: &str) -> TResult<TimeTz> {
    iso::parse_iso_time(s)
}
/// `datetime.datetime.isoformat(dt)` with default `sep='T'`, `timespec='auto'`.
pub fn format_iso_datetime(dt: &DateTime) -> String {
    iso::format_iso_datetime(dt)
}
/// `datetime.date.isoformat(d)`.
pub fn format_iso_date(d: &Date) -> String {
    iso::format_iso_date(d)
}
/// `datetime.time.isoformat(t)` (timespec='auto').
pub fn format_iso_time(t: &TimeTz) -> String {
    iso::format_iso_time(t)
}

// ---------------------------------------------------------------- RFC 822 / 2822
/// `email.utils.format_datetime(dt)` (usegmt=False): naive → `-0000` zone.
pub fn format_rfc822(dt: &DateTime) -> String {
    rfc822::format_rfc822(dt)
}
/// `email.utils.parsedate_to_datetime(s)`; error mapping as CPython (ValueError/TypeError
/// collapse to `Value`).
pub fn parse_rfc822(s: &str) -> TResult<DateTime> {
    rfc822::parse_rfc822(s)
}

// ---------------------------------------------------------------- timestamps
/// `marshmallow.utils.timestamp(dt)`: naive treated as UTC. Returns POSIX seconds as
/// CPython's float computation would (bit-identical f64).
pub fn timestamp(dt: &DateTime) -> f64 {
    ts::timestamp(dt)
}
/// `marshmallow.utils.from_timestamp(value)` after the `float(value)` and negativity checks:
/// `datetime.fromtimestamp(value, tz=UTC).replace(tzinfo=None)`.
pub fn from_timestamp(value: f64) -> TResult<DateTime> {
    ts::from_timestamp(value)
}

// ---------------------------------------------------------------- strftime / strptime
/// `dt.strftime(fmt)` for C-locale directives. Returns `Unsupported` for directives
/// whose output depends on locale/platform (callers then use the host's strftime).
pub fn strftime(dt: &DateTime, fmt: &str) -> TResult<String> {
    strtime::strftime(dt, fmt)
}
/// `datetime.datetime.strptime(s, fmt)` (C locale, `_strptime` semantics).
pub fn strptime(s: &str, fmt: &str) -> TResult<DateTime> {
    strtime::strptime(s, fmt)
}
