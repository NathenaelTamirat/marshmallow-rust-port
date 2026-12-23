//! Leaf conversions that would otherwise run pure-Python stdlib code (uuid, ipaddress,
//! email.utils, _strptime). Each fast path is taken only when the value's type is exactly the
//! stdlib type and the relevant stdlib methods are unmodified; everything else calls the
//! Python reference implementation, so results (and raised exception types) are identical.

use crate::globals::G;
use crate::pyutil::*;
use crate::watch;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyDateTime, PyDelta, PyDeltaAccess, PyDict, PyString, PyTzInfo};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Whether the stdlib methods our fast paths reproduce are still the original ones.
#[derive(Clone, Copy, Default)]
pub struct StdFlags {
    pub uuid_str: bool,
    pub uuid_init: bool,
    pub ipv4_fmt: bool,
    pub ipv4_init: bool,
    pub ipv6_init: bool,
}

static STD_GEN: AtomicU64 = AtomicU64::new(0);
static STD: Mutex<StdFlags> = Mutex::new(StdFlags {
    uuid_str: false,
    uuid_init: false,
    ipv4_fmt: false,
    ipv4_init: false,
    ipv6_init: false,
});
#[allow(clippy::type_complexity)]
static ORIG: Mutex<Option<Vec<(Obj, &'static str, Obj)>>> = Mutex::new(None);

/// Capture originals (called once from `_init`) and watch the stdlib class dicts.
pub fn init_std(py: Python<'_>, g: &G) -> PyResult<()> {
    let mut v = Vec::new();
    let uuid = g.uuid_cls.bind(py);
    let v4 = g.ipv4addr.bind(py);
    let v6 = g.ipv6addr.bind(py);
    let ipmod = py.import("ipaddress")?;
    let classes = [
        uuid.clone(),
        v4.clone(),
        v6.clone(),
        ipmod.getattr("_BaseAddress")?,
        ipmod.getattr("_BaseV4")?,
        ipmod.getattr("_IPAddressBase")?,
    ];
    for c in &classes {
        for base in c.getattr("__mro__")?.try_iter()? {
            if let Some(d) = watch::type_dict(&base?) {
                watch::watch_shared(&d);
            }
        }
    }
    for (c, n) in [
        (uuid, "__str__"),
        (uuid, "__init__"),
        (uuid, "__setattr__"),
        (v4, "__str__"),
        (v4, "compressed"),
        (v4, "exploded"),
        (v4, "_explode_shorthand_ip_string"),
        (v4, "_string_from_ip_int"),
        (v4, "__init__"),
        (v6, "__init__"),
    ] {
        v.push((c.clone().unbind(), n, c.getattr(n)?.unbind()));
    }
    *ORIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
    STD_GEN.store(0, Ordering::Relaxed);
    Ok(())
}

pub fn std_flags(py: Python<'_>) -> StdFlags {
    let gen = watch::SHARED_GEN.load(Ordering::Relaxed);
    if STD_GEN.load(Ordering::Relaxed) == gen {
        return *STD.lock().unwrap_or_else(|e| e.into_inner());
    }
    let orig = ORIG.lock().unwrap_or_else(|e| e.into_inner());
    let ok = |i: usize| -> bool {
        match orig.as_ref() {
            Some(v) => {
                let Some((c, n, o)) = v.get(i) else {
                    return false;
                };
                match c.bind(py).getattr(*n) {
                    Ok(cur) => cur.is(o.bind(py)) || (cur.as_ptr() == o.as_ptr()),
                    Err(_) => false,
                }
            }
            None => false,
        }
    };
    // bound-method comparisons for classmethods are by underlying function
    let f = StdFlags {
        uuid_str: ok(0),
        uuid_init: ok(1) && ok(2),
        ipv4_fmt: ok(3) && ok(4) && ok(5) && ok(6) && classmethod_ok(py, &orig, 7),
        ipv4_init: ok(8),
        ipv6_init: ok(9),
    };
    drop(orig);
    *STD.lock().unwrap_or_else(|e| e.into_inner()) = f;
    STD_GEN.store(gen, Ordering::Relaxed);
    f
}

fn classmethod_ok(py: Python<'_>, orig: &Option<Vec<(Obj, &'static str, Obj)>>, i: usize) -> bool {
    let Some(v) = orig.as_ref() else { return false };
    let Some((c, n, o)) = v.get(i) else {
        return false;
    };
    let Ok(cur) = c.bind(py).getattr(*n) else {
        return false;
    };
    let f1 = cur.getattr("__func__");
    let f2 = o.bind(py).getattr("__func__");
    matches!((f1, f2), (Ok(a), Ok(b)) if a.is(&b))
}

// ------------------------------------------------------------------ UUID

/// `str(value)` for a UUID field.
pub fn uuid_to_str<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if type_ptr(value) as *mut pyo3::ffi::PyObject == g.uuid_cls.as_ptr() && std_flags(py).uuid_str
    {
        let i = value.getattr(intern!(py, "int"))?;
        if let Ok(n) = i.extract::<u128>() {
            return Ok(PyString::new(py, fmt::uuid(n).as_str()).into_any());
        }
    }
    py_str(value)
}

/// Construct `uuid.UUID(int=n)` exactly as `UUID.__init__(hex)` would for a parsed hex.
pub fn make_uuid<'py>(py: Python<'py>, g: &G, n: u128) -> PyResult<Bound<'py, PyAny>> {
    let cls = g.uuid_cls.bind(py);
    let obj = cls.call_method1(intern!(py, "__new__"), (cls,))?;
    generic_setattr(&obj, intern!(py, "int"), &n.into_pyobject(py)?.into_any())?;
    generic_setattr(&obj, intern!(py, "is_safe"), g.safe_uuid_unknown.bind(py))?;
    Ok(obj)
}

pub enum UuidParse<'py> {
    Ok(Bound<'py, PyAny>),
    Invalid,
}

/// `uuid.UUID(value)` for an exact `str`; Invalid where CPython raises ValueError.
pub fn parse_uuid_str<'py>(
    py: Python<'py>,
    g: &G,
    s: &Bound<'py, PyAny>,
) -> PyResult<Option<UuidParse<'py>>> {
    if !std_flags(py).uuid_init {
        return Ok(None);
    }
    let st = s.cast::<PyString>().map_err(PyErr::from)?;
    let text = match st.to_str() {
        Ok(t) => t,
        Err(_) => return Ok(None), // lone surrogates: let CPython decide
    };
    match marshmallow_core::uuid::parse_uuid(text) {
        Ok(n) => Ok(Some(UuidParse::Ok(make_uuid(py, g, n)?))),
        Err(()) => Ok(Some(UuidParse::Invalid)),
    }
}

// ------------------------------------------------------------------ IP

/// `value.exploded` / `value.compressed`.
pub fn ip_to_str<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    exploded: bool,
) -> PyResult<Bound<'py, PyAny>> {
    if type_ptr(value) as *mut pyo3::ffi::PyObject == g.ipv4addr.as_ptr() && std_flags(py).ipv4_fmt
    {
        let ip = value.getattr(intern!(py, "_ip"))?;
        if let Ok(n) = ip.extract::<u32>() {
            return Ok(PyString::new(py, fmt::ipv4(n).as_str()).into_any());
        }
    }
    if exploded {
        value.getattr(intern!(py, "exploded"))
    } else {
        value.getattr(intern!(py, "compressed"))
    }
}

pub fn make_ipv4<'py>(py: Python<'py>, g: &G, n: u32) -> PyResult<Bound<'py, PyAny>> {
    let cls = g.ipv4addr.bind(py);
    let obj = cls.call_method1(intern!(py, "__new__"), (cls,))?;
    generic_setattr(&obj, intern!(py, "_ip"), &n.into_pyobject(py)?.into_any())?;
    Ok(obj)
}

pub fn make_ipv6<'py>(
    py: Python<'py>,
    g: &G,
    n: u128,
    scope: Option<String>,
) -> PyResult<Bound<'py, PyAny>> {
    let cls = g.ipv6addr.bind(py);
    let obj = cls.call_method1(intern!(py, "__new__"), (cls,))?;
    let scope_obj = match scope {
        Some(s) => PyString::new(py, &s).into_any(),
        None => py.None().into_bound(py),
    };
    generic_setattr(&obj, intern!(py, "_scope_id"), &scope_obj)?;
    generic_setattr(&obj, intern!(py, "_ip"), &n.into_pyobject(py)?.into_any())?;
    Ok(obj)
}

/// kind: 0 = IPv4Address, 1 = IPv6Address, 2 = ip_address. Returns Ok(None) when the native
/// parser does not apply (caller uses the Python constructor); Ok(Some(Err(()))) = invalid.
pub fn parse_ip<'py>(
    py: Python<'py>,
    g: &G,
    text: &Bound<'py, PyAny>,
    kind: u8,
) -> PyResult<Option<Result<Bound<'py, PyAny>, ()>>> {
    if !is_exact_str(text) {
        return Ok(None);
    }
    let fl = std_flags(py);
    let t = match text.cast::<PyString>().map_err(PyErr::from)?.to_str() {
        Ok(t) => t,
        Err(_) => return Ok(None),
    };
    use marshmallow_core::ip;
    match kind {
        0 if fl.ipv4_init => Ok(Some(match ip::parse_ipv4(t) {
            Ok(n) => Ok(make_ipv4(py, g, n)?),
            Err(_) => Err(()),
        })),
        1 if fl.ipv6_init => Ok(Some(match ip::parse_ipv6(t) {
            Ok((n, s)) => Ok(make_ipv6(py, g, n, s)?),
            Err(_) => Err(()),
        })),
        2 if fl.ipv4_init && fl.ipv6_init => Ok(Some(match ip::parse_ip(t) {
            Ok(ip::IpAddr::V4(n)) => Ok(make_ipv4(py, g, n)?),
            Ok(ip::IpAddr::V6(n, s)) => Ok(make_ipv6(py, g, n, s)?),
            Err(_) => Err(()),
        })),
        _ => Ok(None),
    }
}

// ------------------------------------------------------------------ temporal

/// Set to true once marshmallow-core's temporal module is implemented and verified.
pub const CORE_TEMPORAL: bool = true;

fn utc_offset_us(py: Python<'_>, g: &G, dt: &Bound<'_, PyAny>) -> PyResult<Option<Option<i64>>> {
    // Returns Some(None) for naive, Some(Some(us)) for a datetime.timezone offset, None when
    // the tzinfo is not exactly datetime.timezone (caller falls back to Python).
    let tz = dt.getattr(intern!(py, "tzinfo"))?;
    if tz.is_none() {
        return Ok(Some(None));
    }
    if tz.is(g.utc.bind(py)) {
        // `datetime.timezone.utc` (exact type, fixed zero offset)
        return Ok(Some(Some(0)));
    }
    if type_ptr(&tz) as *mut pyo3::ffi::PyObject != g.timezone_cls.as_ptr() {
        return Ok(None);
    }
    let off = tz.call_method1(intern!(py, "utcoffset"), (py.None(),))?;
    let d = off.cast::<PyDelta>().map_err(PyErr::from)?;
    let us = (d.get_days() as i64 * 86400 + d.get_seconds() as i64) * 1_000_000
        + d.get_microseconds() as i64;
    Ok(Some(Some(us)))
}

fn to_core_dt(
    py: Python<'_>,
    g: &G,
    v: &Bound<'_, PyAny>,
) -> PyResult<Option<marshmallow_core::temporal::DateTime>> {
    use marshmallow_core::temporal as t;
    use pyo3::types::{PyDateAccess, PyTimeAccess};
    if type_ptr(v) as *mut pyo3::ffi::PyObject != g.datetime_cls.as_ptr() {
        return Ok(None);
    }
    let Some(off) = utc_offset_us(py, g, v)? else {
        return Ok(None);
    };
    let d = v.cast::<PyDateTime>().map_err(PyErr::from)?;
    Ok(Some(t::DateTime {
        date: t::Date {
            year: d.get_year(),
            month: d.get_month(),
            day: d.get_day(),
        },
        time: t::Time {
            hour: d.get_hour(),
            minute: d.get_minute(),
            second: d.get_second(),
            microsecond: d.get_microsecond(),
        },
        offset: off.map(|us| t::UtcOffset {
            total_microseconds: us,
        }),
        fold: d.get_fold() as u8,
    }))
}

pub fn from_core_dt<'py>(
    py: Python<'py>,
    _g: &G,
    d: &marshmallow_core::temporal::DateTime,
) -> PyResult<Bound<'py, PyAny>> {
    let tz: Option<Bound<'py, PyTzInfo>> = match d.offset {
        None => None,
        Some(o) => Some(fixed_tz(py, o.total_microseconds)?),
    };
    let dt = PyDateTime::new_with_fold(
        py,
        d.date.year,
        d.date.month,
        d.date.day,
        d.time.hour,
        d.time.minute,
        d.time.second,
        d.time.microsecond,
        tz.as_ref(),
        d.fold != 0,
    )?;
    Ok(dt.into_any())
}

fn utc_offset_of(py: Python<'_>, g: &G, tz: &Bound<'_, PyAny>) -> PyResult<Option<Option<i64>>> {
    if tz.is_none() {
        return Ok(Some(None));
    }
    if type_ptr(tz) as *mut pyo3::ffi::PyObject != g.timezone_cls.as_ptr() {
        return Ok(None);
    }
    let off = tz.call_method1(intern!(py, "utcoffset"), (py.None(),))?;
    let d = off.cast::<PyDelta>().map_err(PyErr::from)?;
    Ok(Some(Some(
        (d.get_days() as i64 * 86400 + d.get_seconds() as i64) * 1_000_000
            + d.get_microseconds() as i64,
    )))
}

fn core_time(t: &Bound<'_, PyAny>) -> PyResult<marshmallow_core::temporal::Time> {
    use pyo3::types::{PyTime, PyTimeAccess};
    let t = t.cast::<PyTime>().map_err(PyErr::from)?;
    Ok(marshmallow_core::temporal::Time {
        hour: t.get_hour(),
        minute: t.get_minute(),
        second: t.get_second(),
        microsecond: t.get_microsecond(),
    })
}

/// `dt.datetime.isoformat(v)` (0) / `dt.time.isoformat(v)` (1) / `dt.date.isoformat(v)` (2).
pub fn iso_format<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    which: u8,
) -> PyResult<Bound<'py, PyAny>> {
    use marshmallow_core::temporal as t;
    use pyo3::types::{PyDate, PyDateAccess};
    if CORE_TEMPORAL {
        let tp = type_ptr(value) as *mut pyo3::ffi::PyObject;
        match which {
            0 if tp == g.datetime_cls.as_ptr() => {
                if let Some(d) = to_core_dt(py, g, value)? {
                    return Ok(PyString::new(
                        py,
                        fmt::iso_datetime(&d.date, &d.time, d.offset.map(|o| o.total_microseconds))
                            .as_str(),
                    )
                    .into_any());
                }
            }
            1 if tp == g.time_cls.as_ptr() => {
                let tz = value.getattr(intern!(py, "tzinfo"))?;
                if let Some(off) = utc_offset_of(py, g, &tz)? {
                    let tt = t::TimeTz {
                        time: core_time(value)?,
                        offset: off.map(|us| t::UtcOffset {
                            total_microseconds: us,
                        }),
                        fold: 0,
                    };
                    return Ok(PyString::new(py, &t::format_iso_time(&tt)).into_any());
                }
            }
            2 if tp == g.date_cls.as_ptr() => {
                let d = value.cast::<PyDate>().map_err(PyErr::from)?;
                let dd = t::Date {
                    year: d.get_year(),
                    month: d.get_month(),
                    day: d.get_day(),
                };
                return Ok(PyString::new(py, fmt::iso_date(&dd).as_str()).into_any());
            }
            _ => {}
        }
    }
    let f = match which {
        0 => g.sf_dt_iso.bind(py),
        1 => g.sf_time_iso.bind(py),
        _ => g.sf_date_iso.bind(py),
    };
    call1(f, value)
}

/// `datetime.timezone(timedelta(microseconds=us))` through the datetime C API
/// (`TimeZone_FromTimeZone(delta, NULL)` is what the constructor calls; offset 0 yields the
/// `timezone.utc` singleton, exactly as CPython).
fn fixed_tz(py: Python<'_>, us: i64) -> PyResult<Bound<'_, PyTzInfo>> {
    let secs = us.div_euclid(1_000_000);
    let micros = us.rem_euclid(1_000_000);
    let secs = i32::try_from(secs)
        .map_err(|_| pyo3::exceptions::PyOverflowError::new_err("offset out of range"))?;
    let delta = PyDelta::new(py, 0, secs, micros as i32, true)?;
    PyTzInfo::fixed_offset(py, delta)
}

fn offset_tz<'py>(
    py: Python<'py>,
    _g: &G,
    off: Option<marshmallow_core::temporal::UtcOffset>,
) -> PyResult<Option<Bound<'py, PyTzInfo>>> {
    match off {
        None => Ok(None),
        Some(o) => Ok(Some(fixed_tz(py, o.total_microseconds)?)),
    }
}

/// `dt.datetime.fromisoformat(v)` (0) / `dt.time.fromisoformat(v)` (1) / `dt.date.fromisoformat(v)` (2).
pub fn iso_parse<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    which: u8,
) -> PyResult<Bound<'py, PyAny>> {
    use marshmallow_core::temporal as t;
    use pyo3::types::{PyDate, PyTime};
    // The native ISO parser implements the CPython 3.12 grammar. Later versions changed it, even
    // in patch releases: 3.13.18 and 3.14.11 reject an empty fraction ("00:00:00.Z") that 3.13.12
    // and 3.14.3 accept, 3.14 accepts hour 24 and 3.15 rejects UTC offsets with minutes >= 60.
    // So from 3.13 on CPython parses.
    if CORE_TEMPORAL && !cfg!(Py_3_13) && is_exact_str(value) {
        if let Ok(s) = value.cast::<PyString>().map_err(PyErr::from)?.to_str() {
            match which {
                0 => {
                    return match t::parse_iso_datetime(s) {
                        Ok(d) => from_core_dt(py, g, &d),
                        // Any native failure: CPython decides (exact error message, and the
                        // accepted grammar is version-dependent, e.g. 3.14 accepts hour 24).
                        Err(_) => call1(iso_parse_fn(g, which).bind(py), value),
                    };
                }
                1 => {
                    return match t::parse_iso_time(s) {
                        Ok(tt) => {
                            let tz = offset_tz(py, g, tt.offset)?;
                            Ok(PyTime::new_with_fold(
                                py,
                                tt.time.hour,
                                tt.time.minute,
                                tt.time.second,
                                tt.time.microsecond,
                                tz.as_ref(),
                                tt.fold != 0,
                            )?
                            .into_any())
                        }
                        // Any native failure: CPython decides (exact error message, and the
                        // accepted grammar is version-dependent, e.g. 3.14 accepts hour 24).
                        Err(_) => call1(iso_parse_fn(g, which).bind(py), value),
                    };
                }
                _ => {
                    return match t::parse_iso_date(s) {
                        Ok(d) => Ok(PyDate::new(py, d.year, d.month, d.day)?.into_any()),
                        // Any native failure: CPython decides (exact error message, and the
                        // accepted grammar is version-dependent, e.g. 3.14 accepts hour 24).
                        Err(_) => call1(iso_parse_fn(g, which).bind(py), value),
                    };
                }
            }
        }
    }
    call1(iso_parse_fn(g, which).bind(py), value)
}

fn iso_parse_fn(g: &G, which: u8) -> &Obj {
    match which {
        0 => &g.df_dt_iso,
        1 => &g.df_time_iso,
        _ => &g.df_date_iso,
    }
}

/// `email.utils.format_datetime(value)`.
pub fn rfc_format<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if CORE_TEMPORAL {
        if let Some(d) = to_core_dt(py, g, value)? {
            return Ok(
                PyString::new(py, &marshmallow_core::temporal::format_rfc822(&d)).into_any(),
            );
        }
    }
    call1(g.sf_rfc.bind(py), value)
}

/// `utils.timestamp(value)` / `utils.timestamp_ms(value)`.
pub fn timestamp<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    ms: bool,
) -> PyResult<Bound<'py, PyAny>> {
    if CORE_TEMPORAL {
        if let Some(d) = to_core_dt(py, g, value)? {
            let ts = marshmallow_core::temporal::timestamp(&d);
            let v = if ms { ts * 1000.0 } else { ts };
            return Ok(v.into_pyobject(py)?.into_any());
        }
    }
    call1(
        if ms {
            g.sf_timestamp_ms.bind(py)
        } else {
            g.sf_timestamp.bind(py)
        },
        value,
    )
}

/// `email.utils.parsedate_to_datetime(value)`; Err for every exception CPython would raise
/// (the caller maps the caught set to the field's "invalid" error).
pub fn rfc_parse<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if CORE_TEMPORAL && is_exact_str(value) {
        if let Ok(s) = value.cast::<PyString>().map_err(PyErr::from)?.to_str() {
            return match marshmallow_core::temporal::parse_rfc822(s) {
                Ok(d) => from_core_dt(py, g, &d),
                Err(_) => Err(pyo3::exceptions::PyValueError::new_err(
                    "Invalid date value or format",
                )),
            };
        }
    }
    call1(g.df_rfc.bind(py), value)
}

/// `utils.from_timestamp(value)` / `from_timestamp_ms(value)`.
pub fn from_timestamp<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    ms: bool,
) -> PyResult<Bound<'py, PyAny>> {
    if CORE_TEMPORAL {
        if is_true_or_false(value) {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "Not a valid POSIX timestamp",
            ));
        }
        let f = py_float(value)?;
        let mut x: f64 = f.extract()?;
        if ms {
            x /= 1000.0;
        }
        if x < 0.0 {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "Not a valid POSIX timestamp",
            ));
        }
        return match marshmallow_core::temporal::from_timestamp(x) {
            Ok(d) => from_core_dt(py, g, &d),
            Err(_) => Err(pyo3::exceptions::PyValueError::new_err(
                "Timestamp is too large",
            )),
        };
    }
    call1(
        if ms {
            g.df_timestamp_ms.bind(py)
        } else {
            g.df_timestamp.bind(py)
        },
        value,
    )
}

/// `dt.datetime.strptime(value, fmt)` (+ `.time()` / `.date()`).
pub fn strptime<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    fmt: &Bound<'py, PyAny>,
    which: u8,
) -> PyResult<Bound<'py, PyAny>> {
    let mut native: Option<Bound<'py, PyAny>> = None;
    if CORE_TEMPORAL && is_exact_str(value) && is_exact_str(fmt) {
        let s = value.cast::<PyString>().map_err(PyErr::from)?.to_str().ok();
        let f = fmt.cast::<PyString>().map_err(PyErr::from)?.to_str().ok();
        if let (Some(s), Some(f)) = (s, f) {
            // Locale-dependent directives (and %Z, whose result carries a tz name) go to CPython.
            let locale_dep = ["%a", "%A", "%b", "%B", "%c", "%x", "%X", "%p", "%Z", "%%"]
                .iter()
                .any(|d| f.contains(d));
            if !locale_dep {
                // On any native failure CPython's own `strptime` decides: it raises the exact
                // ValueError (message and type, which becomes the field error's `__cause__`),
                // and its grammar is version-dependent (3.15 lets `%z` match an empty offset
                // and adds `%:z`, which the native parser rejects).
                if let Ok(d) = marshmallow_core::temporal::strptime(s, f) {
                    native = Some(from_core_dt(py, g, &d)?);
                }
            }
        }
    }
    let dt = match native {
        Some(d) => d,
        None => g
            .datetime_cls
            .bind(py)
            .call_method1(intern!(py, "strptime"), (value, fmt))?,
    };
    match which {
        1 => dt.call_method0(intern!(py, "time")),
        2 => dt.call_method0(intern!(py, "date")),
        _ => Ok(dt),
    }
}

/// `utils.timedelta_to_microseconds(value) / unit` (int true division).
pub fn timedelta_div<'py>(
    py: Python<'py>,
    g: &G,
    value: &Bound<'py, PyAny>,
    unit: &Bound<'py, PyAny>,
    unit_i: Option<i64>,
) -> PyResult<Bound<'py, PyAny>> {
    if type_ptr(value) as *mut pyo3::ffi::PyObject == g.timedelta_cls.as_ptr() {
        let d = value.cast::<PyDelta>().map_err(PyErr::from)?;
        let us: i128 = (d.get_days() as i128 * 86400 + d.get_seconds() as i128) * 1_000_000
            + d.get_microseconds() as i128;
        const LIM: i128 = 1 << 53;
        if let Some(u) = unit_i {
            if us.abs() <= LIM && (u as i128) <= LIM {
                return Ok(((us as f64) / (u as f64)).into_pyobject(py)?.into_any());
            }
        }
        let n = us.into_pyobject(py)?.into_any();
        return n.div(unit);
    }
    let us = call1(g.utils_timedelta_to_us.bind(py), value)?;
    us.div(unit)
}

/// `dt.timedelta(**{precision: value})`.
pub fn make_timedelta<'py>(
    py: Python<'py>,
    g: &G,
    precision: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let kw = PyDict::new(py);
    kw.set_item(precision, value)?;
    g.timedelta_cls.bind(py).call((), Some(&kw))
}

/// Allocation-free formatters for the hottest leaf conversions (byte-identical to
/// `str(uuid)`, `str(IPv4Address)`, `datetime.isoformat()` / `date.isoformat()` for naive
/// values; verified by python_tests_native fuzz tests).
pub mod fmt {
    use marshmallow_core::temporal::{Date, Time};

    pub struct Buf<const N: usize> {
        b: [u8; N],
        n: usize,
    }

    impl<const N: usize> Buf<N> {
        fn new() -> Self {
            Buf { b: [0; N], n: 0 }
        }
        #[inline]
        fn push(&mut self, c: u8) {
            self.b[self.n] = c;
            self.n += 1;
        }
        #[inline]
        fn digits(&mut self, mut v: u32, width: usize) {
            let mut i = width;
            while i > 0 {
                i -= 1;
                self.b[self.n + i] = b'0' + (v % 10) as u8;
                v /= 10;
            }
            self.n += width;
        }
        pub fn as_str(&self) -> &str {
            // Only ASCII bytes are ever written.
            std::str::from_utf8(&self.b[..self.n]).unwrap_or("")
        }
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";

    pub fn uuid(v: u128) -> Buf<36> {
        let mut b = Buf::<36>::new();
        for i in 0..32 {
            if i == 8 || i == 12 || i == 16 || i == 20 {
                b.push(b'-');
            }
            let nib = ((v >> (124 - 4 * i)) & 0xf) as usize;
            b.push(HEX[nib]);
        }
        b
    }

    pub fn ipv4(v: u32) -> Buf<15> {
        let mut b = Buf::<15>::new();
        for i in 0..4 {
            if i > 0 {
                b.push(b'.');
            }
            let o = (v >> (24 - 8 * i)) & 0xff;
            let w = if o >= 100 {
                3
            } else if o >= 10 {
                2
            } else {
                1
            };
            b.digits(o, w);
        }
        b
    }

    pub fn iso_date(d: &Date) -> Buf<10> {
        let mut b = Buf::<10>::new();
        b.digits(d.year as u32, 4);
        b.push(b'-');
        b.digits(d.month as u32, 2);
        b.push(b'-');
        b.digits(d.day as u32, 2);
        b
    }

    /// `datetime.isoformat()` (`sep='T'`, `timespec='auto'`); `offset_us` = utcoffset() in
    /// microseconds for aware values (CPython `format_utcoffset` with ':' separators).
    pub fn iso_datetime(d: &Date, t: &Time, offset_us: Option<i64>) -> Buf<48> {
        let mut b = Buf::<48>::new();
        b.digits(d.year as u32, 4);
        b.push(b'-');
        b.digits(d.month as u32, 2);
        b.push(b'-');
        b.digits(d.day as u32, 2);
        b.push(b'T');
        b.digits(t.hour as u32, 2);
        b.push(b':');
        b.digits(t.minute as u32, 2);
        b.push(b':');
        b.digits(t.second as u32, 2);
        if t.microsecond != 0 {
            b.push(b'.');
            b.digits(t.microsecond, 6);
        }
        if let Some(off) = offset_us {
            let (sign, a) = if off < 0 { (b'-', -off) } else { (b'+', off) };
            let micro = (a % 1_000_000) as u32;
            let secs = a / 1_000_000;
            b.push(sign);
            b.digits((secs / 3600) as u32, 2);
            b.push(b':');
            b.digits(((secs % 3600) / 60) as u32, 2);
            if micro != 0 || secs % 60 != 0 {
                b.push(b':');
                b.digits((secs % 60) as u32, 2);
                if micro != 0 {
                    b.push(b'.');
                    b.digits(micro, 6);
                }
            }
        }
        b
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn formats() {
            assert_eq!(
                super::uuid(0x12345678_1234_5678_1234_567812345678).as_str(),
                "12345678-1234-5678-1234-567812345678"
            );
            assert_eq!(super::ipv4(0xC0A80001).as_str(), "192.168.0.1");
            assert_eq!(super::ipv4(0).as_str(), "0.0.0.0");
            let d = marshmallow_core::temporal::Date {
                year: 2024,
                month: 2,
                day: 9,
            };
            let t = |us| marshmallow_core::temporal::Time {
                hour: 7,
                minute: 5,
                second: 3,
                microsecond: us,
            };
            assert_eq!(
                super::iso_datetime(&d, &t(0), None).as_str(),
                "2024-02-09T07:05:03"
            );
            assert_eq!(
                super::iso_datetime(&d, &t(5), Some(0)).as_str(),
                "2024-02-09T07:05:03.000005+00:00"
            );
            assert_eq!(
                super::iso_datetime(&d, &t(0), Some(-19_800_000_000)).as_str(),
                "2024-02-09T07:05:03-05:30"
            );
            assert_eq!(
                super::iso_datetime(&d, &t(0), Some(-1)).as_str(),
                "2024-02-09T07:05:03-00:00:00.000001"
            );
            assert_eq!(
                super::iso_datetime(&d, &t(0), Some(3_723_000_000)).as_str(),
                "2024-02-09T07:05:03+01:02:03"
            );
        }
    }
}
