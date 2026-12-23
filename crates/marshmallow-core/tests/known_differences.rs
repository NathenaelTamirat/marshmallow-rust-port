//! Assertions for every entry of KNOWN_DIFFERENCES.md.

use marshmallow_core::errors::ErrorStore;
use marshmallow_core::ip;
use marshmallow_core::pyformat::{self, FormatError};
use marshmallow_core::temporal::{self, Date, DateTime, TemporalError, Time, UtcOffset};

fn dt(offset: Option<i64>) -> DateTime {
    DateTime {
        date: Date {
            year: 2020,
            month: 5,
            day: 17,
        },
        time: Time {
            hour: 13,
            minute: 4,
            second: 5,
            microsecond: 6,
        },
        offset: offset.map(|o| UtcOffset {
            total_microseconds: o,
        }),
        fold: 0,
    }
}

#[test]
fn kd1_scoped_ipv6_exploded() {
    let a = ip::parse_ip("fe80::1%eth0").unwrap();
    assert!(ip::format_ip_exploded_checked(&a).is_err());
    assert_eq!(
        ip::format_ip_exploded(&a),
        "fe80:0000:0000:0000:0000:0000:0000:0001"
    );
    let i = ip::parse_ip_interface("fe80::1%eth0/64").unwrap();
    assert_eq!(
        ip::format_interface_exploded(&i),
        "fe80:0000:0000:0000:0000:0000:0000:0001/64"
    );
}

#[test]
fn kd2_error_store_starts_none() {
    let st = ErrorStore::new();
    assert_eq!(st.errors, None);
    assert!(!st.has_errors());
}

fn un<T>(r: Result<T, TemporalError>) -> bool {
    matches!(r, Err(TemporalError::Unsupported(_)))
}

#[test]
fn kd3_unsupported() {
    assert!(un(temporal::strptime("UTC", "%Z")));
    assert!(un(temporal::strptime("1 1", "%d %d")));
    assert!(un(temporal::strptime(
        "Tue Mar  3 12:00:00 2020 2020",
        "%c %Y"
    )));
    for f in ["%c", "%x", "%X", "%s", "%Q", "%", "%Ey", "%Od"] {
        assert!(un(temporal::strftime(&dt(None), f)), "{f}");
    }
    let mut small = dt(None);
    small.date.year = 999;
    for f in ["%Y", "%C", "%F"] {
        assert!(un(temporal::strftime(&small, f)), "{f}");
    }
    assert!(un(temporal::strftime(&dt(Some(0)), "%Z")));
    assert_eq!(temporal::strftime(&dt(None), "%Z").unwrap(), "");
    assert!(un(temporal::strftime(&dt(None), "a\0b")));
}

#[test]
fn kd5_from_timestamp_boundary() {
    assert!(matches!(
        temporal::from_timestamp(6.776803619167679e16),
        Err(TemporalError::Value(_))
    ));
    assert!(matches!(
        temporal::from_timestamp(6.77680361916768e16),
        Err(TemporalError::Os(_))
    ));
    assert!(matches!(
        temporal::from_timestamp(2f64.powi(63)),
        Err(TemporalError::Overflow(_))
    ));
}

#[test]
fn kd6_c_locale_patterns() {
    let d = temporal::strptime("Tue Mar  3 12:00:00 2020", "%c").unwrap();
    assert_eq!(
        (d.date.year, d.date.month, d.date.day, d.time.hour),
        (2020, 3, 3, 12)
    );
    let d = temporal::strptime("03/04/20", "%x").unwrap();
    assert_eq!((d.date.year, d.date.month, d.date.day), (2020, 3, 4));
}

#[test]
fn kd8_pyformat_tail() {
    let r = |t: &str| {
        pyformat::format(t, |f| {
            if f.name.starts_with('a') {
                Some(format!("<{}>", f.name))
            } else {
                None
            }
        })
    };
    assert_eq!(r("{a.x}"), Ok("<a.x>".into()));
    assert!(matches!(r("{a.}"), Err(FormatError::Malformed(_))));
    assert!(matches!(r("{a[0}"), Err(FormatError::Malformed(_))));
    assert!(matches!(r("{b.}"), Err(FormatError::MissingKey(k)) if k == "b"));
}
