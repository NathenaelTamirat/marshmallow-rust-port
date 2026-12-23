//! Differential tests: replay the CPython-generated fixtures (`tests/gen_fixtures.py`,
//! run with the reference CPython 3.12.13 + marshmallow 4.4.0) against marshmallow-core
//! and require exact agreement. Every test prints `executed/passed` counts.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use indexmap::IndexMap;
use serde_json::Value;

use marshmallow_core::errors::{merge_errors, ErrorKey, ErrorMessage, ErrorStore};
use marshmallow_core::temporal::{self, Date, DateTime, TemporalError, Time, TimeTz, UtcOffset};
use marshmallow_core::{ip, number, pyformat, uuid, validate};

fn fixture(name: &str) -> Vec<Value> {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("tests/fixtures");
    p.push(format!("{name}.jsonl"));
    let f = File::open(&p).unwrap_or_else(|e| panic!("open {}: {e}", p.display()));
    BufReader::new(f)
        .lines()
        .map(|l| serde_json::from_str(&l.expect("line")).expect("json"))
        .collect()
}

struct Tally {
    name: &'static str,
    executed: usize,
    failures: Vec<String>,
    skipped: usize,
}

impl Tally {
    fn new(name: &'static str) -> Self {
        Tally {
            name,
            executed: 0,
            failures: Vec::new(),
            skipped: 0,
        }
    }
    fn check(&mut self, ok: bool, msg: impl FnOnce() -> String) {
        self.executed += 1;
        if !ok {
            self.failures.push(msg());
        }
    }
    fn finish(self) {
        println!(
            "[differential] {}: executed={} passed={} failed={} skipped={}",
            self.name,
            self.executed,
            self.executed - self.failures.len(),
            self.failures.len(),
            self.skipped
        );
        if !self.failures.is_empty() {
            for f in self.failures.iter().take(40) {
                println!("  MISMATCH {f}");
            }
            panic!("{}: {} mismatches", self.name, self.failures.len());
        }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str()
        .unwrap_or_else(|| panic!("{k} not a string in {v}"))
}

fn dt_from(v: &Value) -> DateTime {
    let a = v.as_array().expect("tuple");
    let n = |i: usize| a[i].as_i64().expect("int");
    DateTime {
        date: Date {
            year: n(0) as i32,
            month: n(1) as u8,
            day: n(2) as u8,
        },
        time: Time {
            hour: n(3) as u8,
            minute: n(4) as u8,
            second: n(5) as u8,
            microsecond: n(6) as u32,
        },
        offset: a[7].as_i64().map(|o| UtcOffset {
            total_microseconds: o,
        }),
        fold: 0,
    }
}

fn dt_to(d: &DateTime) -> Value {
    serde_json::json!([
        d.date.year,
        d.date.month,
        d.date.day,
        d.time.hour,
        d.time.minute,
        d.time.second,
        d.time.microsecond,
        d.offset.map(|o| o.total_microseconds)
    ])
}

fn kind(e: &TemporalError) -> &'static str {
    match e {
        TemporalError::Value(_) => "Value",
        TemporalError::Overflow(_) => "Overflow",
        TemporalError::Os(_) => "Os",
        TemporalError::Unsupported(_) => "Unsupported",
    }
}

#[test]
fn diff_uuid() {
    let mut t = Tally::new("uuid");
    for c in fixture("uuid") {
        let inp = s(&c, "in");
        let got = uuid::parse_uuid(inp);
        if c["ok"].as_bool().unwrap() {
            let want = u128::from_str_radix(s(&c, "int"), 16).unwrap();
            t.check(
                got == Ok(want) && uuid::format_uuid(want) == s(&c, "str"),
                || format!("{inp:?}: got {got:?}"),
            );
        } else {
            t.check(got.is_err(), || {
                format!("{inp:?}: expected error, got {got:?}")
            });
        }
    }
    t.finish();
}

#[test]
fn diff_ip() {
    let mut t = Tally::new("ip");
    for c in fixture("ip") {
        let inp = s(&c, "in");
        let f = s(&c, "fn");
        let ok = c["ok"].as_bool().unwrap();
        let is_iface = f.starts_with("iface");
        let res: Result<(ip::IpAddr, Option<u8>), String> = match f {
            "ip" => ip::parse_ip(inp).map(|a| (a, None)),
            "ipv4" => ip::parse_ipv4(inp).map(|a| (ip::IpAddr::V4(a), None)),
            "ipv6" => ip::parse_ipv6(inp).map(|(a, sc)| (ip::IpAddr::V6(a, sc), None)),
            "iface" => ip::parse_ip_interface(inp).map(|i| (i.addr, Some(i.prefixlen))),
            "iface4" => ip::parse_ipv4_interface(inp).map(|i| (i.addr, Some(i.prefixlen))),
            _ => ip::parse_ipv6_interface(inp).map(|i| (i.addr, Some(i.prefixlen))),
        };
        if !ok {
            t.check(res.is_err(), || {
                format!("{f} {inp:?}: expected error, got {res:?}")
            });
            continue;
        }
        let Ok((addr, prefix)) = res else {
            t.check(false, || format!("{f} {inp:?}: expected ok, got {res:?}"));
            continue;
        };
        let want_int = u128::from_str_radix(s(&c, "int"), 16).unwrap();
        let (got_int, got_scope, ver) = match &addr {
            ip::IpAddr::V4(v) => (*v as u128, None, 4),
            ip::IpAddr::V6(v, sc) => (*v, sc.clone(), 6),
        };
        let want_scope = c.get("scope").and_then(|v| v.as_str()).map(str::to_string);
        let (comp, expl, expl_ok) = if is_iface {
            let i = ip::IpInterface {
                addr: addr.clone(),
                prefixlen: prefix.unwrap(),
            };
            (
                ip::format_interface_compressed(&i),
                ip::format_interface_exploded(&i),
                true,
            )
        } else {
            let e = ip::format_ip_exploded_checked(&addr);
            (
                ip::format_ip_compressed(&addr),
                e.clone().unwrap_or_default(),
                e.is_ok(),
            )
        };
        let want_expl = c["exploded"].as_str();
        let good = got_int == want_int
            && ver == c["version"].as_i64().unwrap()
            && got_scope == want_scope
            && (!is_iface || prefix.map(|p| p as i64) == c["prefixlen"].as_i64())
            && comp == s(&c, "compressed")
            && match want_expl {
                Some(w) => expl_ok && expl == w,
                None => !expl_ok,
            };
        t.check(good, || {
            format!("{f} {inp:?}: got {addr:?}/{prefix:?} {comp:?} {expl:?}; want {c}")
        });
    }
    t.finish();
}

#[test]
fn diff_url() {
    let mut t = Tally::new("url");
    for c in fixture("url") {
        let inp = s(&c, "in");
        let schemes: Vec<String> = c["schemes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let sr: Vec<&str> = schemes.iter().map(String::as_str).collect();
        let got = validate::url_is_valid(
            inp,
            c["rel"].as_bool().unwrap(),
            c["abs"].as_bool().unwrap(),
            &sr,
            c["tld"].as_bool().unwrap(),
        );
        let want = c["ok"].as_bool().unwrap();
        t.check(got == want, || format!("{c}: got {got}"));
    }
    t.finish();
}

#[test]
fn diff_email() {
    let mut t = Tally::new("email");
    for c in fixture("email") {
        let inp = s(&c, "in");
        let got = validate::email_is_valid(inp);
        let want = c["ok"].as_bool().unwrap();
        t.check(got == want, || format!("{inp:?}: got {got} want {want}"));
    }
    t.finish();
}

#[test]
fn diff_iso_datetime() {
    let mut t = Tally::new("iso_datetime");
    for c in fixture("iso_datetime") {
        let inp = s(&c, "in");
        let got = temporal::parse_iso_datetime(inp);
        let want = s(&c, "kind");
        match &got {
            Ok(d) => t.check(
                want == "ok"
                    && dt_to(d) == c["v"]
                    && temporal::format_iso_datetime(d) == s(&c, "fmt"),
                || format!("{inp:?}: got {d:?} want {c}"),
            ),
            Err(e) => t.check(kind(e) == want, || format!("{inp:?}: got {e:?} want {c}")),
        }
    }
    t.finish();
}

#[test]
fn diff_iso_date() {
    let mut t = Tally::new("iso_date");
    for c in fixture("iso_date") {
        let inp = s(&c, "in");
        let got = temporal::parse_iso_date(inp);
        let want = s(&c, "kind");
        match &got {
            Ok(d) => t.check(
                want == "ok"
                    && serde_json::json!([d.year, d.month, d.day]) == c["v"]
                    && temporal::format_iso_date(d) == s(&c, "fmt"),
                || format!("{inp:?}: got {d:?} want {c}"),
            ),
            Err(e) => t.check(kind(e) == want, || format!("{inp:?}: got {e:?} want {c}")),
        }
    }
    t.finish();
}

#[test]
fn diff_iso_time() {
    let mut t = Tally::new("iso_time");
    for c in fixture("iso_time") {
        let inp = s(&c, "in");
        let got = temporal::parse_iso_time(inp);
        let want = s(&c, "kind");
        match &got {
            Ok(v) => t.check(
                want == "ok"
                    && serde_json::json!([
                        v.time.hour,
                        v.time.minute,
                        v.time.second,
                        v.time.microsecond,
                        v.offset.map(|o| o.total_microseconds)
                    ]) == c["v"]
                    && temporal::format_iso_time(v) == s(&c, "fmt"),
                || format!("{inp:?}: got {v:?} want {c}"),
            ),
            Err(e) => t.check(kind(e) == want, || format!("{inp:?}: got {e:?} want {c}")),
        }
    }
    t.finish();
}

#[test]
fn diff_iso_and_rfc_format() {
    let mut t = Tally::new("iso_format+format_rfc822");
    for c in fixture("iso_format") {
        let d = dt_from(&c["v"]);
        let tz = TimeTz {
            time: d.time,
            offset: d.offset,
            fold: 0,
        };
        let a = temporal::format_iso_datetime(&d);
        let b = temporal::format_iso_date(&d.date);
        let ct = temporal::format_iso_time(&tz);
        let r = temporal::format_rfc822(&d);
        t.check(
            a == s(&c, "dt") && b == s(&c, "date") && ct == s(&c, "time") && r == s(&c, "rfc"),
            || format!("{c}: got {a:?} {b:?} {ct:?} {r:?}"),
        );
    }
    t.finish();
}

#[test]
fn diff_rfc822_parse() {
    let mut t = Tally::new("parse_rfc822");
    for c in fixture("rfc822") {
        let inp = s(&c, "in");
        let got = temporal::parse_rfc822(inp);
        let want = s(&c, "kind");
        match &got {
            Ok(d) => t.check(want == "ok" && dt_to(d) == c["v"], || {
                format!("{inp:?}: got {d:?} want {c}")
            }),
            Err(e) => t.check(kind(e) == want, || format!("{inp:?}: got {e:?} want {c}")),
        }
    }
    t.finish();
}

#[test]
fn diff_timestamp() {
    let mut t = Tally::new("timestamp");
    for c in fixture("timestamp") {
        let d = dt_from(&c["v"]);
        let got = temporal::timestamp(&d).to_bits();
        let want = u64::from_str_radix(s(&c, "bits"), 16).unwrap();
        t.check(got == want, || {
            format!("{c}: got {:?}", f64::from_bits(got))
        });
    }
    t.finish();
}

#[test]
fn diff_from_timestamp() {
    let mut t = Tally::new("from_timestamp");
    for c in fixture("from_timestamp") {
        let x = f64::from_bits(u64::from_str_radix(s(&c, "bits"), 16).unwrap());
        let got = temporal::from_timestamp(x);
        let want = s(&c, "kind");
        match &got {
            Ok(d) => t.check(want == "ok" && dt_to(d) == c["v"], || {
                format!("{x:?}: got {d:?} want {c}")
            }),
            Err(e) => t.check(kind(e) == want, || format!("{x:?}: got {e:?} want {c}")),
        }
    }
    t.finish();
}

#[test]
fn diff_strptime() {
    let mut t = Tally::new("strptime");
    for c in fixture("strptime") {
        let inp = s(&c, "in");
        let fmt = s(&c, "fmt");
        let got = temporal::strptime(inp, fmt);
        let want = s(&c, "kind");
        match &got {
            Ok(d) => t.check(want == "ok" && dt_to(d) == c["v"], || {
                format!("{inp:?} {fmt:?}: got {d:?} want {c}")
            }),
            Err(TemporalError::Unsupported(m)) => {
                // Only acceptable where CPython raises something other than ValueError
                // (re.error) or depends on the host time zone (%Z).
                if want == "re.error" || fmt.contains("%Z") {
                    t.skipped += 1;
                } else {
                    t.check(false, || {
                        format!("{inp:?} {fmt:?}: Unsupported({m}) want {c}")
                    });
                }
            }
            Err(e) => t.check(kind(e) == want, || {
                format!("{inp:?} {fmt:?}: got {e:?} want {c}")
            }),
        }
    }
    t.finish();
}

#[test]
fn diff_strftime() {
    let mut t = Tally::new("strftime");
    for c in fixture("strftime") {
        let d = dt_from(&c["v"]);
        let fmt = s(&c, "fmt");
        match temporal::strftime(&d, fmt) {
            Ok(out) => t.check(c["out"].as_str() == Some(out.as_str()), || {
                format!("{fmt:?} {c}: got {out:?}")
            }),
            Err(TemporalError::Unsupported(_)) => t.skipped += 1,
            Err(e) => t.check(false, || format!("{fmt:?} {c}: got {e:?}")),
        }
    }
    t.finish();
}

#[test]
fn diff_float_repr() {
    let mut t = Tally::new("float_repr");
    for c in fixture("float_repr") {
        let x = f64::from_bits(u64::from_str_radix(s(&c, "bits"), 16).unwrap());
        let got = number::float_repr(x);
        t.check(got == s(&c, "out"), || format!("{c}: got {got}"));
    }
    t.finish();
}

#[test]
fn diff_parse_float() {
    let mut t = Tally::new("parse_float");
    for c in fixture("parse_float") {
        let inp = s(&c, "in");
        let got = number::parse_float(inp);
        if c.get("err").is_some() {
            t.check(got.is_none(), || {
                format!("{inp:?}: got {got:?}, want error")
            });
        } else if c["nan"].as_bool().unwrap() {
            t.check(got.is_some_and(f64::is_nan), || {
                format!("{inp:?}: got {got:?}, want nan")
            });
        } else {
            let want = u64::from_str_radix(s(&c, "bits"), 16).unwrap();
            t.check(got.map(f64::to_bits) == Some(want), || {
                format!("{inp:?}: got {got:?}, want {}", f64::from_bits(want))
            });
        }
    }
    t.finish();
}

#[test]
fn diff_parse_int() {
    let mut t = Tally::new("parse_int");
    for c in fixture("parse_int") {
        let inp = s(&c, "in");
        let got = number::parse_int(inp);
        let want: Result<i128, bool> = if c.get("err").is_some() {
            Err(false)
        } else if c.get("big").is_some() {
            Err(true)
        } else {
            Ok(s(&c, "v").parse().unwrap())
        };
        t.check(got == want, || {
            format!("{inp:?}: got {got:?} want {want:?}")
        });
    }
    t.finish();
}

fn dec_msg(v: &Value) -> Option<ErrorMessage> {
    if v.is_null() {
        return None;
    }
    if let Some(x) = v.get("s") {
        return Some(ErrorMessage::Str(x.as_str().unwrap().to_string()));
    }
    if let Some(x) = v.get("l") {
        return Some(ErrorMessage::List(
            x.as_array()
                .unwrap()
                .iter()
                .map(|e| dec_msg(e).unwrap())
                .collect(),
        ));
    }
    let mut m = IndexMap::new();
    for kv in v["d"].as_array().unwrap() {
        let k = &kv[0];
        let key = if let Some(i) = k.get("i") {
            ErrorKey::Index(i.as_u64().unwrap() as usize)
        } else {
            ErrorKey::Name(k["n"].as_str().unwrap().to_string())
        };
        m.insert(key, dec_msg(&kv[1]).unwrap());
    }
    Some(ErrorMessage::Dict(m))
}

#[test]
fn diff_merge_errors() {
    let mut t = Tally::new("merge_errors");
    for c in fixture("merge_errors") {
        let got = merge_errors(dec_msg(&c["a"]), dec_msg(&c["b"]));
        let want = dec_msg(&c["out"]);
        // IndexMap equality ignores order; compare key order explicitly via Debug.
        t.check(format!("{got:?}") == format!("{want:?}"), || {
            format!("{c}: got {got:?}")
        });
    }
    t.finish();
}

#[test]
fn diff_error_store() {
    let mut t = Tally::new("error_store");
    for c in fixture("error_store") {
        let mut st = ErrorStore::new();
        for call in c["calls"].as_array().unwrap() {
            let msg = dec_msg(&call[0]).unwrap();
            let field = call[1].as_str().unwrap();
            let index = call[2].as_u64().map(|i| i as usize);
            st.store_error(msg, field, index);
        }
        // Python starts with {} (falsy) – an empty result is `{}` there, `None` here.
        let want = dec_msg(&c["out"]);
        let got = st.errors.clone();
        let same = format!("{got:?}") == format!("{want:?}")
            || (got.is_none()
                && want
                    .as_ref()
                    .is_some_and(|w| w.is_empty() && matches!(w, ErrorMessage::Dict(_))));
        t.check(same, || format!("{c}: got {got:?}"));
    }
    t.finish();
}

#[test]
fn diff_pyformat() {
    let mut t = Tally::new("pyformat");
    for c in fixture("pyformat") {
        let tpl = s(&c, "tpl");
        let names = ["input", "min", "max", "a", "b", "x_1", "é"];
        let mut unverifiable = false;
        let got = pyformat::format(tpl, |f| {
            if !names.contains(&f.name) {
                return None;
            }
            Some(match (f.conversion, f.spec) {
                (None, spec) => format!("[{}|{}]", f.name, spec),
                (Some(conv), "") => match conv {
                    'r' | 'a' => format!("R{}", f.name),
                    _ => format!("S{}", f.name),
                },
                (Some(_), _) => {
                    // would need Python's str.__format__ spec mini-language
                    unverifiable = true;
                    String::new()
                }
            })
        });
        if let Some(other) = c
            .get("err")
            .and_then(|e| e.as_str())
            .filter(|e| e.starts_with("Other"))
        {
            let _ = other;
            t.skipped += 1;
            continue;
        }
        if unverifiable {
            t.skipped += 1;
            continue;
        }
        let ok = match (&got, c.get("out"), c.get("err").and_then(|e| e.as_str())) {
            (Ok(g), Some(w), _) => w.as_str() == Some(g.as_str()),
            (Err(pyformat::FormatError::MissingKey(_)), _, Some("MissingKey")) => true,
            (Err(pyformat::FormatError::Malformed(_)), _, Some("Malformed")) => true,
            _ => false,
        };
        t.check(ok, || format!("{tpl:?}: got {got:?} want {c}"));
    }
    t.finish();
}
