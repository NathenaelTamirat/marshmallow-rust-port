"""Differential fixture generator for marshmallow-core.

Run with the *reference* interpreter (CPython 3.12 + original marshmallow 4.4.0):

    .venv-ref/bin/python crates/marshmallow-core/tests/gen_fixtures.py

Writes JSON-lines files to ``tests/fixtures/``. Each line holds an input and the
behaviour CPython exhibits for it (result or exception kind). The Rust integration test
``tests/differential.rs`` replays every line against marshmallow-core and asserts exact
equality. Inputs = hand-picked edge cases + a seeded random corpus (malformed, Unicode,
boundary strings). Output is deterministic for a given seed.
"""

import datetime as dt
import email.utils
import ipaddress
import json
import math
import os
import random
import re
import struct
import sys
import uuid

import marshmallow
from marshmallow import validate
from marshmallow.error_store import ErrorStore, merge_errors

assert sys.version_info[:2] == (3, 12), sys.version

SEED = 20251222
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures")
os.makedirs(OUT, exist_ok=True)
R = random.Random(SEED)
UTC = dt.timezone.utc


def has_surrogate(s):
    return any(0xD800 <= ord(c) <= 0xDFFF for c in s)


class Writer:
    def __init__(self, name):
        self.name = name
        self.f = open(os.path.join(OUT, name + ".jsonl"), "w", encoding="utf-8")
        self.n = 0
        self.seen = set()

    def write(self, obj, key=None):
        if key is not None:
            if key in self.seen:
                return
            self.seen.add(key)
        self.f.write(json.dumps(obj, ensure_ascii=True, sort_keys=True) + "\n")
        self.n += 1

    def close(self):
        self.f.close()
        print(f"{self.name}: {self.n} cases")


# ---------------------------------------------------------------- mutation helpers

NOISE = list(
    "0123456789abcdefABCDEF:-.,_+ /%[]{}TZWtzw@#?'\"\\\t\n"
) + [
    "\u0663",  # ARABIC-INDIC DIGIT THREE
    "\uff15",  # FULLWIDTH DIGIT FIVE
    "\u00b2",  # SUPERSCRIPT TWO
    "\u3000",  # IDEOGRAPHIC SPACE
    "\u00a0",
    "\u2003",
    "\x1c",
    "\x85",
    "\x00",
    "\u00e9",
    "\u0130",
    "\u0131",
    "\u017f",
    "\u212a",
    "\u00df",
    "\u0301",
    "\U0001f600",
    "\u2028",
    "\u200b",
    "\u0967",  # DEVANAGARI DIGIT ONE
    "\U0001d7ce",  # MATHEMATICAL BOLD DIGIT ZERO
]


def mutate(s, n=None):
    s = list(s)
    for _ in range(n if n is not None else R.randint(1, 3)):
        op = R.random()
        if op < 0.35 and s:
            s[R.randrange(len(s))] = R.choice(NOISE)
        elif op < 0.65:
            s.insert(R.randint(0, len(s)), R.choice(NOISE))
        elif op < 0.9 and s:
            del s[R.randrange(len(s))]
        elif s:
            i = R.randrange(len(s))
            j = R.randrange(len(s))
            s[i], s[j] = s[j], s[i]
    return "".join(s)


def rand_noise(maxlen=12):
    return "".join(R.choice(NOISE) for _ in range(R.randint(0, maxlen)))


def exc_kind(e):
    if isinstance(e, OverflowError):
        return "Overflow"
    if isinstance(e, OSError):
        return "Os"
    if isinstance(e, ValueError):
        return "Value"
    return "Other:" + type(e).__name__


# ---------------------------------------------------------------- uuid


def gen_uuid():
    w = Writer("uuid")
    base = []
    for _ in range(300):
        u = uuid.UUID(int=R.getrandbits(128))
        h = u.hex
        forms = [
            str(u),
            h,
            h.upper(),
            "{" + str(u) + "}",
            "urn:uuid:" + str(u),
            "uuid:" + h,
            "{{" + h + "}}}",
            " " + h[1:],
            "+" + h[1:],
            "-" + h[1:],
            "0x" + h[2:],
            "0X" + h[2:],
            "0x_" + h[3:],
            h[:10] + "_" + h[11:],
            h[:10] + "__" + h[12:],
            "_" + h[1:],
            h[1:] + "_",
            h[1:] + "\u3000",
            "\u00a0" + h[1:],
            h.replace("0", "\u0660"),
            "urn:" + "urn:" + h,
            str(u).replace("-", "--"),
            "-" * 5 + h,
            h[:16] + "-" + h[16:],
        ]
        base.extend(forms)
    special = [
        "",
        "0" * 32,
        "f" * 32,
        "g" * 32,
        "0" * 31,
        "0" * 33,
        "{}",
        "urn:uuid:",
        "12345678-1234-5678-1234-56781234567",
        "12345678123456781234567812345678\n",
        "\t1234567812345678123456781234567",
        "1234567812345678123456781234567\x1c",
        "\u0663" * 32,
        "\uff15" * 32,
        "0x" + "0" * 30,
        "0_" + "0" * 30,
        "+0x" + "0" * 29,
        " 0x" + "0" * 29,
    ]
    corpus = special + base
    for b in list(base):
        if R.random() < 0.6:
            corpus.append(mutate(b))
    for s in corpus:
        if has_surrogate(s):
            continue
        try:
            v = uuid.UUID(s).int
            w.write({"in": s, "ok": True, "int": "%032x" % v, "str": str(uuid.UUID(int=v))}, key=s)
        except ValueError:
            w.write({"in": s, "ok": False}, key=s)
    w.close()


# ---------------------------------------------------------------- ip


def ip_record(fn, s):
    rec = {"fn": fn, "in": s}
    try:
        if fn == "ip":
            a = ipaddress.ip_address(s)
        elif fn == "ipv4":
            a = ipaddress.IPv4Address(s)
        elif fn == "ipv6":
            a = ipaddress.IPv6Address(s)
        elif fn == "iface":
            a = ipaddress.ip_interface(s)
        elif fn == "iface4":
            a = ipaddress.IPv4Interface(s)
        else:
            a = ipaddress.IPv6Interface(s)
    except ValueError:
        rec["ok"] = False
        return rec
    rec["ok"] = True
    rec["version"] = a.version
    rec["int"] = "%x" % int(a)
    if a.version == 6:
        rec["scope"] = a.scope_id
    if fn.startswith("iface"):
        rec["prefixlen"] = a.network.prefixlen
    rec["compressed"] = a.compressed
    try:
        rec["exploded"] = a.exploded
    except ValueError:
        rec["exploded"] = None
    return rec


def gen_ip():
    w = Writer("ip")
    corpus = [
        "", "0.0.0.0", "255.255.255.255", "256.0.0.0", "1.2.3", "1.2.3.4.5", "01.2.3.4",
        "1.2.3.04", "0.0.0.00", "1.2.3.4 ", " 1.2.3.4", "1..3.4", "1.2.3.4/24",
        "\u0661.2.3.4", "1.2.3.\uff14", "::", "::1", "1::", "1:2:3:4:5:6:7:8", "1:2:3:4:5:6:7::",
        "::2:3:4:5:6:7:8", "1:2:3:4:5:6:7:8:9", "1::2::3", ":1:2:3:4:5:6:7", "1:2:3:4:5:6:7:",
        "::ffff:1.2.3.4", "::ffff:0102:0304", "::1.2.3.4", "1:2:3:4:5:6:1.2.3.4",
        "1:2:3:4:5:6:7:1.2.3.4", "fe80::1%eth0", "fe80::1%", "fe80::1%a%b", "fe80::1%%",
        "::ffff:1.2.3.4%x", "1:0:0:2:0:0:0:3", "1:0:0:2:0:0:3:4", "0:0:1:0:0:0:0:0",
        "1:0:1:0:1:0:1:0", "12345::", "1:2:3:4:5:6:7:8%", "a" * 50 + "::",
        "1.2.3.4/0.0.0.255", "1.2.3.4/255.255.255.0", "1.2.3.4/255.0.255.0", "1.2.3.4/32",
        "1.2.3.4/33", "1.2.3.4/024", "1.2.3.4/+24", "1.2.3.4/ 24", "1.2.3.4/", "1.2.3.4//24",
        "1.2.3.4/0.0.0.0", "1.2.3.4/255.255.255.255", "::1/128", "::1/129", "::1/0", "::1/ffff::",
        "fe80::1%eth0/64", "::ffff:1.2.3.4/64", "::ffff:1.2.3.4/96", "1.2.3.4/" + "0" * 4300,
        "1.2.3.4/" + "0" * 4301, "::/" + "0" * 10 + "64", "::1/\u0662\u0664",
        "1:2:3:4:5:6:7:8/64", "::/0", "1.2.3.4/1.2.3.4", "1.2.3.4/0.255.255.255",
        "1.2.3.4/128.0.0.0", "1.2.3.4/127.255.255.255", "\u0130::", "ff\u212a::",
    ]
    for _ in range(600):
        v4 = ".".join(str(R.randint(0, 255)) for _ in range(4))
        corpus.append(v4)
        corpus.append(v4 + "/" + str(R.randint(0, 33)))
        mask = (0xFFFFFFFF << (32 - R.randint(0, 32))) & 0xFFFFFFFF
        corpus.append(v4 + "/" + str(ipaddress.IPv4Address(mask)))
        corpus.append(v4 + "/" + str(ipaddress.IPv4Address(mask ^ 0xFFFFFFFF)))
        corpus.append(v4 + "/" + str(ipaddress.IPv4Address(R.getrandbits(32))))
        bits = R.getrandbits(128)
        if R.random() < 0.3:
            # many zero groups
            groups = [R.choice([0, 0, 0, R.getrandbits(16)]) for _ in range(8)]
            bits = 0
            for g in groups:
                bits = (bits << 16) | g
        if R.random() < 0.1:
            bits = (0xFFFF << 32) | R.getrandbits(32)
        a6 = ipaddress.IPv6Address(bits)
        corpus.append(a6.compressed)
        corpus.append(a6.exploded)
        corpus.append(a6.compressed.upper())
        corpus.append(a6.compressed + "/" + str(R.randint(0, 130)))
        if R.random() < 0.3:
            corpus.append(a6.compressed + "%" + R.choice(["eth0", "1", "lo", "\u00e9", "a/b", "x y"]))
    corpus += [mutate(c) for c in list(corpus) if len(c) < 100 and R.random() < 0.5]
    corpus += [rand_noise(16) for _ in range(500)]
    for s in corpus:
        if has_surrogate(s):
            continue
        for fn in ["ip", "ipv4", "ipv6", "iface", "iface4", "iface6"]:
            w.write(ip_record(fn, s), key=(fn, s))
    w.close()


# ---------------------------------------------------------------- url / email


def gen_url():
    w = Writer("url")
    base = [
        "http://example.org", "https://example.org/", "http://www.example.com/path/to/x?q=1#frag",
        "ftp://user:pass@ftp.example.org:21/file", "http://localhost", "http://localhost:8000/",
        "http://127.0.0.1", "http://127.0.0.1:8080/x", "http://[::1]", "http://[2001:db8::1]:80/",
        "http://example", "http://exa_mple.org", "http://-example.org", "http://example-.org",
        "http://ex--ample.org", "http://xn--bcher-kva.example", "http://b\u00fccher.example",
        "http://\u0130stanbul.tr", "http://example.\u017forg", "http://\u212aelvin.org",
        "http://example.org.", "http://example.co.uk", "http://a.b", "http://a.bc",
        "http://" + "a" * 63 + ".com", "http://" + "a" * 64 + ".com", "http://example.org:",
        "http://example.org:abc", "http://example.org/ space", "http://example.org/\u3000x",
        "http://example.org\n", "http://example.org/\n", "file:///tmp/x", "FILE:///tmp/x",
        "file://localhost/x", "file:///", "file://", "gopher://example.org", "HTTP://EXAMPLE.ORG",
        "hTtP://example.org", "http//example.org", "://example.org", "http:///example.org",
        "/relative/path", "relative/path", "?q=1", "#frag", "/", "", " ", "//example.org",
        "http://user@example.org", "http://us%20er@example.org", "http://us%2er@example.org",
        "http://example.org?x", "http://example.org#x", "http://example.org/\x85",
        "http://1.2.3.4.5", "http://999.999.999.999", "http://[::g]", "http://[]",
        "http://example.org/" + "\u00e9" * 3, "http://\u00e9\u00e9.\u00e9\u00e9",
        "http://\U0001f600.com", "http://exa\u0301mple.com", "ftps://x.y", "http://x.y\u2028",
        "custom+scheme://example.org", "a.b-c+d://example.org", "http://example.org:65536",
        "http://\uff11\uff12\uff13.1.1.1", "http://1.2.3.\u0663", "http://example.org:\u0663",
    ]
    corpus = list(base)
    for b in base:
        for _ in range(6):
            corpus.append(mutate(b))
    for _ in range(600):
        host = ".".join(
            "".join(R.choice("abcxyz09-\u00e9\u0130") for _ in range(R.randint(1, 8)))
            for _ in range(R.randint(1, 4))
        )
        corpus.append(R.choice(["http", "https", "ftp", "file", "HTTP", "x"]) + "://" + host + R.choice(["", "/", "/a b", ":80", "/?q", "\n"]))
    scheme_sets = [None, ["http", "https", "ftp", "ftps"], ["file"], ["custom+scheme", "a.b-c+d", "http"], ["\u0130"]]
    for s in corpus:
        if has_surrogate(s):
            continue
        for rel, ab in [(False, True), (True, True), (True, False)]:
            for tld in (True, False):
                for si, schemes in enumerate(scheme_sets):
                    if si and R.random() < 0.6:
                        continue
                    v = validate.URL(relative=rel, absolute=ab, require_tld=tld, schemes=schemes)
                    try:
                        v(s)
                        ok = True
                    except marshmallow.ValidationError:
                        ok = False
                    w.write(
                        {"in": s, "rel": rel, "abs": ab, "tld": tld, "schemes": sorted(v.schemes), "ok": ok},
                        key=(s, rel, ab, tld, si),
                    )
    w.close()


def gen_email():
    w = Writer("email")
    base = [
        "niceandsimple@example.com", "very.common@example.com", "a.little.lengthy.but.fine@dept.example.com",
        "disposable.style.email.with+symbol@example.com", "other.email-with-dash@example.com",
        "user@localhost", "user@LOCALHOST", "user@[192.168.2.1]", "user@[256.0.0.1]", "user@[1.2.3]",
        "user@[IPv6:2001:db8::1]", '"much.more unusual"@example.com', '"much.more"@example.com',
        '"very.unusual.@.unusual.com"@example.com', '"\\a"@example.com', '"a\\"b"@example.com',
        "\u00fc\u00f1\u00ee\u00e7\u00f8\u00f0\u00e9@example.com", "\u00fc\u00f1\u00ee\u00e7\u00f8\u00f0\u00e9@\u00fc\u00f1\u00ee\u00e7\u00f8\u00f0\u00e9.com",
        "e\u0301@example.com", "\u00b2@example.com", "\u0663@example.com", "_@example.com",
        "a\u2028@example.com", "a\u203f@example.com", "a\u00b7b@example.com",
        "Abc.example.com", "A@b@c@example.com", 'a"b(c)d,e:f;g<h>i[j\\k]l@example.com',
        "just\"not\"right@example.com", "this is\"not\\allowed@example.com", "user@example.com\n",
        "user\n@example.com", "user@example", "user@-example.com", "user@example-.com",
        "user@" + "a" * 63 + ".com", "user@" + "a" * 64 + ".com", "@example.com", "user@", "",
        "user@.com", "user@example..com", "user.@example.com", ".user@example.com", "us..er@example.com",
        "user@ex_ample.com", "user@\u0130stanbul.tr", "user@exa\u0301mple.com", "user@\U0001f600.com",
        "\U0001f600@example.com", "user@example.c", "user@example.co", "user@123.123.123.123",
        "user@example.org.", "\x01@example.com", '"\x01"@example.com', '"\x7f"@example.com',
        "a" * 200 + "@example.com",
    ]
    corpus = list(base)
    for b in base:
        for _ in range(12):
            corpus.append(mutate(b))
    for _ in range(6000):
        user = "".join(R.choice("abc.+-_!#$%&'*/=?^`{|}~\"\\ @\u00e9\u0301\u00b2\u0663") for _ in range(R.randint(0, 8)))
        dom = ".".join("".join(R.choice("abc09-_\u00e9\u0130[]") for _ in range(R.randint(0, 7))) for _ in range(R.randint(1, 3)))
        corpus.append(user + "@" + dom)
    v = validate.Email()
    for s in corpus:
        if has_surrogate(s):
            continue
        try:
            v(s)
            ok = True
        except marshmallow.ValidationError:
            ok = False
        w.write({"in": s, "ok": ok}, key=s)
    w.close()


# ---------------------------------------------------------------- temporal


def off_us(td):
    return (td.days * 86400 + td.seconds) * 1000000 + td.microseconds


def dt_tuple(d):
    off = d.utcoffset()
    return [d.year, d.month, d.day, d.hour, d.minute, d.second, d.microsecond, None if off is None else off_us(off)]


def rand_datetime(aware=None):
    y = R.choice([1, 2, 99, 999, 1000, 1899, 1900, 1969, 1970, 2000, 2020, 2024, 9999, R.randint(1, 9999)])
    m = R.randint(1, 12)
    d = R.randint(1, 28 if m == 2 else 30)
    us = R.choice([0, 0, R.randint(0, 999999), 1, 999999, 123000])
    base = dt.datetime(y, m, d, R.randint(0, 23), R.randint(0, 59), R.randint(0, 59), us)
    if aware is None:
        aware = R.random() < 0.6
    if aware:
        kind = R.random()
        if kind < 0.3:
            off = dt.timedelta(0)
        elif kind < 0.7:
            off = dt.timedelta(minutes=R.randint(-1439, 1439))
        elif kind < 0.9:
            off = dt.timedelta(seconds=R.randint(-86399, 86399))
        else:
            off = dt.timedelta(microseconds=R.randint(-86399999999, 86399999999))
        base = base.replace(tzinfo=dt.timezone(off))
    return base


ISO_NOISE_EXTRA = ["T", " ", "Z", "+", "-", ":", ".", ",", "W", "\x00", "\u00e9", "\u20ac", "\U0001f600", "t", "z"]


def iso_corpus():
    corpus = []
    for _ in range(2500):
        d = rand_datetime()
        sep = R.choice(["T", "T", " ", "t", "x", "\u00e9", "\U0001f600", "\x00", "-", "1"])
        try:
            s = d.isoformat(sep=sep, timespec=R.choice(["auto", "hours", "minutes", "seconds", "milliseconds", "microseconds"]))
        except ValueError:
            s = d.isoformat()
        corpus.append(s)
        variants = [
            s.replace("-", "", 2),
            s.replace(":", ""),
            s.replace("+00:00", "Z"),
            s.replace(".", ","),
            s + "Z",
            s[:-1],
            s[: R.randint(0, len(s))],
            d.date().isoformat(),
            d.date().isoformat().replace("-", ""),
            d.time().isoformat(),
            "T" + d.time().isoformat(),
            "%04d-W%02d-%d" % d.isocalendar(),
            "%04dW%02d%d" % d.isocalendar(),
            "%04d-W%02d" % d.isocalendar()[:2],
            "%04dW%02d" % d.isocalendar()[:2],
            ("%04d-W%02d-%d" % d.isocalendar()) + sep + d.time().isoformat(),
            ("%04dW%02d%d" % d.isocalendar()) + sep + d.time().isoformat().replace(":", ""),
            ("%04dW%02d" % d.isocalendar()[:2]) + sep + d.time().isoformat(),
        ]
        corpus.extend(variants)
        for _ in range(2):
            corpus.append(mutate(R.choice(variants + [s])))
    for y in (1, 2004, 2015, 2020, 2021, 9999):
        for wk in (0, 1, 52, 53, 54):
            for dd in (0, 1, 7, 8):
                corpus.append("%04d-W%02d-%d" % (y, wk, dd))
                corpus.append("%04dW%02d%d" % (y, wk, dd))
    corpus += [
        "", "T", "2020", "20201", "202001", "2020-01", "2020-001", "2020001", "2020-01-01",
        "2020-02-30", "0000-01-01", "2020-13-01", "2020-00-10", "2020-01-00", "2020-01-32",
        "2020-01-01T24:00", "2020-01-01T23:59:60", "2020-01-01T12:00+24:00", "2020-01-01T12:00-23:59:59.999999",
        "2020-01-01T12:00+05:99", "2020-01-01T12:00+00:00:00.5", "2020-01-01T12:00:00.", "2020-01-01T12:00:00.Z",
        "2020-01-01T12:00:00:5", "2020-01-01T120000123", "2020-01-01T12:30:+05", "2020-01-01T12.5",
        "2020-01-01T12:00:00.1234567", "2020-01-01T12:00:00.123456789123", "2020-01-01T12:00Z\x00x",
        "20200101\u00e9", "2020W011xy", "2020-W01\x00", "2020-W01-", "2020-W1-11", "2020W01-1",
        "12", "1", "12:0", "1200", "12:00:00.1234567", "12:00z", "12:00Z ", "12:00 ", "T12:00",
        "12:00\x00", "12+05", "12:30+5", "12:30+053", "1230+0530", "\uff11\uff12:00", "12:00\u00e9",
        "T\u00e912:00", "\u00e9" * 7, "9999-12-31T23:59:59.999999", "0001-01-01T00:00:00",
        "9999-W52-6", "9999-W52-5", "0001-W01-1", "2020-01-01T12:00:00+00:00:00.000001",
        "2020-01-01T12:00:00-00:00", "2020-01-01T12:00:00-00:00:00.000001",
    ]
    alphabet = "0123456789" * 3 + "-:T.,+ZW " + "\x00\u00e9t"
    for _ in range(8000):
        corpus.append("".join(R.choice(alphabet) for _ in range(R.randint(0, 28))))
    for _ in range(5000):
        y = "%04d" % R.randint(0, 9999)
        m = "%02d" % R.randint(0, 13)
        d = "%02d" % R.randint(0, 32)
        date = R.choice([y + "-" + m + "-" + d, y + m + d, y + "-W" + m, y + "W" + m + str(R.randint(0, 8)), y + "-W" + m + "-" + str(R.randint(0, 8))])
        hh = "%02d" % R.randint(0, 25)
        mm = "%02d" % R.randint(0, 61)
        ss = "%02d" % R.randint(0, 61)
        frac = R.choice(["", "." + str(R.randint(0, 10 ** R.randint(1, 9))), "," + str(R.randint(0, 999))])
        tm = R.choice([hh, hh + ":" + mm, hh + mm, hh + ":" + mm + ":" + ss, hh + mm + ss]) + frac
        tz = R.choice(["", "Z", "+" + hh, "-" + hh + ":" + mm, "+" + hh + mm, "+" + hh + ":" + mm + ":" + ss + frac, "-" + hh + mm + ss + frac])
        corpus.append(date + R.choice(["T", " ", "", "\u00e9"]) + tm + tz)
        corpus.append(tm + tz)
    return corpus


def gen_iso():
    wdt = Writer("iso_datetime")
    wd = Writer("iso_date")
    wt = Writer("iso_time")
    for s in iso_corpus():
        if has_surrogate(s):
            continue
        try:
            v = dt.datetime.fromisoformat(s)
            wdt.write({"in": s, "kind": "ok", "v": dt_tuple(v), "fmt": v.isoformat()}, key=s)
        except Exception as e:
            wdt.write({"in": s, "kind": exc_kind(e)}, key=s)
        try:
            v = dt.date.fromisoformat(s)
            wd.write({"in": s, "kind": "ok", "v": [v.year, v.month, v.day], "fmt": v.isoformat()}, key=s)
        except Exception as e:
            wd.write({"in": s, "kind": exc_kind(e)}, key=s)
        try:
            v = dt.time.fromisoformat(s)
            off = v.utcoffset()
            wt.write(
                {
                    "in": s,
                    "kind": "ok",
                    "v": [v.hour, v.minute, v.second, v.microsecond, None if off is None else off_us(off)],
                    "fmt": v.isoformat(),
                },
                key=s,
            )
        except Exception as e:
            wt.write({"in": s, "kind": exc_kind(e)}, key=s)
    wdt.close()
    wd.close()
    wt.close()

    # formatting of arbitrary values (incl. offsets with seconds / microseconds)
    w = Writer("iso_format")
    for _ in range(4000):
        d = rand_datetime()
        w.write({"v": dt_tuple(d), "dt": d.isoformat(), "date": d.date().isoformat(), "time": d.timetz().isoformat(), "rfc": email.utils.format_datetime(d)})
    w.close()


def gen_rfc822():
    w = Writer("rfc822")
    corpus = []
    for _ in range(3000):
        d = rand_datetime()
        s = email.utils.format_datetime(d)
        corpus.append(s)
        dn, rest = s.split(", ", 1)
        parts = rest.split(" ")
        variants = [
            rest,
            dn + "," + rest,
            s.replace(" +0000", " GMT"),
            s.replace(" +0000", " UT"),
            s.replace(" -0000", " EST"),
            s[: -6] + " " + R.choice(["EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "AST", "ADT", "Z", "UTC", "XYZ", "est", "e\u017ft", "+99999", "-0000", "+0000", "0", "-0", "+-1", ""]),
            " ".join([parts[1], parts[0]] + parts[2:]),
            " ".join(parts[:2] + [parts[2][2:]] + parts[3:]),
            parts[0] + "-" + parts[1] + "-" + parts[2] + " " + parts[3] + " " + parts[4],
            dn + ", " + " ".join(parts[:3]) + " " + parts[3].replace(":", ".") + " " + parts[4],
            dn + ", " + " ".join(parts[:3]) + " " + parts[3][:5] + " " + parts[4],
            dn + ", " + " ".join(parts[:3]) + " " + parts[3] + parts[4],
            dn + ", " + " ".join([parts[0], parts[1], parts[3], parts[2], parts[4]]),
            dn.upper() + " " + rest,
            dn + ", " + parts[0] + " " + {"Jan": "January", "Feb": "February", "Mar": "March", "Apr": "April", "May": "May", "Jun": "June", "Jul": "July", "Aug": "August", "Sep": "September", "Oct": "October", "Nov": "November", "Dec": "December"}[parts[1]] + " " + " ".join(parts[2:]),
        ]
        corpus.extend(variants)
        corpus.append(mutate(R.choice(variants)))
    corpus += [
        "", " ", "Mon", "Mon, 1 Jan", "1 Jan 2020", "1 Jan 2020 12:00", "Mon, 1 Jan 2020 12:00:00",
        "1 Jan 70 00:00 +0000", "1 Jan 69 00:00 +0000", "1 Jan 68 00:00 +0000", "1 Jan 0 00:00 +0000",
        "1 Jan -5 00:00 +0000", "1 Jan 100 00:00 +0000", "1 Jan 99999 00:00 +0000", "1 Jan 2020 24:00 +0000",
        "1 Jan 2020 23:59:60 +0000", "1 Jan 2020 12:00 +2400", "1 Jan 2020 12:00 +2359", "1 Jan 2020 12:00 -2359",
        "1 Jan 2020 12:00 +9999999999999999999999999", "1 Jan 2020 12:00 -99999999999999999", "1 Jan 2020 12:00 +86400000000",
        "1 Jan 99999999999 12:00 +0000", "1 Jan 99999999999999999999999 12:00 +0000", "99999999999 Jan 2020 12:00",
        "1 Jan 2020 99999999999:00", "31 Feb 2020 12:00", "1 Jan 2020 12.00", "1 Jan 2020 12.00.01", "1 Jan 2020 12.00.01.5",
        "1 Jan 2020 12:00:01:5", "1 Jan 2020 1_2:00", "1 Jan 2\u00b2020 12:00", "1 Jan \u00b22 12:00 2020",
        "1 Jan \u0662\u0660\u0662\u0660 12:00", "\u0661 Jan 2020 12:00", "1 Jan 2020 12:00 +\u0660\u0665\u0660\u0660",
        "1 jan 2020 12:00", "1 JAN 2020 12:00", "1 \u212aan 2020", "Jan 1 2020 12:00", "Jan 1, 2020 12:00",
        "Mon,1 Jan 2020 12:00", "Mon,, 1 Jan 2020 12:00", "x,1 Jan 2020 12:00", "1 Jan 2020, 12:00",
        "1 Jan 2020 12:00,", "1 Jan , 12:00", "1 Jan 2020 12:00-0500", "1 Jan 2020 12:00+0500",
        "01-Jan-2020 12:00 GMT", "Monday, 01-Jan-20 12:00:00 GMT", "1 Jan 2020 12:00:00 +0000 (UTC)",
        "1\u3000Jan\u30002020\u300012:00", "1\x1cJan 2020 12:00", "1\x85Jan 2020 12:00", "1 Jan 2020 :00",
        "1 Jan 2020 12:", "1 Jan 2020 12::", "1 Jan 2020 +5:00", "1 Jan 2020 12:00 +05", "1 Jan 2020 12:00 0x10",
        "1 Jan 2020 12:00 1_000", "1 Jan 2020 12:00 -0", "1 Jan 2020 12:00 +0", "1 Jan 2020 12:00 -00",
    ]
    for s in corpus:
        if has_surrogate(s):
            continue
        try:
            v = email.utils.parsedate_to_datetime(s)
            w.write({"in": s, "kind": "ok", "v": dt_tuple(v)}, key=s)
        except Exception as e:
            w.write({"in": s, "kind": exc_kind(e)}, key=s)
    w.close()


def gen_timestamp():
    from marshmallow import utils

    w = Writer("timestamp")
    for _ in range(4000):
        d = rand_datetime()
        w.write({"v": dt_tuple(d), "bits": "%016x" % struct.unpack("<Q", struct.pack("<d", utils.timestamp(d)))[0]})
    for d in [dt.datetime(1970, 1, 1), dt.datetime(1, 1, 1), dt.datetime(9999, 12, 31, 23, 59, 59, 999999),
              dt.datetime(1969, 12, 31, 23, 59, 59, 999999), dt.datetime(2038, 1, 19, 3, 14, 8)]:
        w.write({"v": dt_tuple(d), "bits": "%016x" % struct.unpack("<Q", struct.pack("<d", utils.timestamp(d)))[0]})
    w.close()

    w = Writer("from_timestamp")
    vals = [0.0, -0.0, 0.5, 1e-6, 5e-7, 1.5e-6, 2.5e-6, 0.4999995, 0.0000005, 1.0000005, 1234567890.123456,
            253402300799.999999, 253402300799.9999995, 253402300800.0, 1e15, 1e16, 6.7e16, 6.8e16,
            6.776803619167679e16, 6.77680361916768e16, 2.0 ** 63, 2.0 ** 63 - 1024, 1e20, math.inf, -math.inf, math.nan,
            -1.0, -0.5, -1e-6, -62135596800.0, -62135596801.0, -62135596800.5, -6.8e16, -2.0 ** 63, -2.0 ** 64,
            -6.776804060974081e16, -6.77680406097408e16, 1e-320, 5e-324]
    for _ in range(3000):
        k = R.random()
        if k < 0.4:
            vals.append(R.uniform(0, 253402300800))
        elif k < 0.6:
            vals.append(R.randint(0, 2 ** 40) / R.choice([1, 2, 4, 10, 1000, 1000000, 3]))
        elif k < 0.75:
            vals.append(R.randint(0, 253402300799) + R.randint(0, 2000000) / 2000000)
        elif k < 0.85:
            vals.append(struct.unpack("<d", struct.pack("<Q", R.getrandbits(64)))[0])
        else:
            vals.append(-R.uniform(0, 7e10))
    for v in vals:
        bits = "%016x" % struct.unpack("<Q", struct.pack("<d", v))[0]
        try:
            d = dt.datetime.fromtimestamp(v, tz=UTC).replace(tzinfo=None)
            w.write({"bits": bits, "kind": "ok", "v": dt_tuple(d)}, key=bits)
        except Exception as e:
            w.write({"bits": bits, "kind": exc_kind(e)}, key=bits)
    w.close()


STRPTIME_FORMATS = [
    "%Y-%m-%d", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S.%f", "%d/%m/%Y", "%m/%d/%y", "%Y%m%d",
    "%H:%M", "%H:%M:%S", "%I:%M %p", "%I:%M:%S%p", "%a %b %d %H:%M:%S %Y", "%A, %B %d, %Y", "%b %d %Y",
    "%B %Y", "%j/%Y", "%Y-%j", "%Y %U %w", "%Y %W %w", "%Y %U %a", "%Y %W %A", "%G-W%V-%u", "%G %V %a",
    "%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%d %H:%M:%S %z", "%z", "%c", "%x", "%X", "%y", "%Y", "%m", "%d", "%%Y%Y",
    "%Od/%Om/%Oy", "%OH:%OM:%OS", "%Ow", "%H%M%S", "%Y-%m-%d'T'%H", "%d.%m.%Y", "%Y年%m月%d日",
    "%d %m", "%d %d", "%Y %G %V %u", "%V", "%G", "%j", "%U", "% d", "%", "%Q", "%O", "%Oz", "%d%",
    "%Y-%m-%d %Z", "%H.%M", "(%Y)", "[%d]", "%Y|%m", "%Y\\%m", "%Y^%m$", "%Y+%m", "%Y{%m}", "%-d",
    "%s", "%e", "%Y\t%m", "%Y\u3000%m", "T%H", "%Y %j %m %d",
]


def strptime_samples(fmt):
    out = []
    for _ in range(15):
        d = rand_datetime(aware=R.random() < 0.5)
        try:
            s = d.strftime(fmt)
        except Exception:
            s = None
        if s is not None:
            out.append(s)
            out.append(s.upper())
            out.append(s.lower())
            out.append(mutate(s))
            out.append(mutate(s, 1))
            out.append(s.replace("0", "\u0660"))
            out.append(s.replace(" ", "  "))
            out.append(s.replace(" ", "\u3000"))
            out.append(s + " ")
            out.append(s.replace("0", " ", 1))
    out += [
        "", "1", "12", "1 1", "2020", "2020-02-29", "1900-02-29", "Feb 29", "2020-366", "2019-366", "9999-366",
        "0000", "0000-01-01", "2020 0 0", "2020 53 6", "2020 00 1", "2020 54 1", "2021 W53 1", "2020-W53-7",
        "+0530", "+05:30", "+05:30:15", "+05:30:15.123", "+0530:15", "+05:3015", "Z", "z", "-00:00",
        "+99:59", "+24:00", "+23:59:59.999999", "12:00 AM", "12:00 PM", "12:00 am", "1:00 pm", "13:00 PM",
        "\u017fun", "SUN", "sun", "\u0130", "Tue Mar  3 12:00:00 2020", "03/03/20", "12:00:61", "12:00:60",
        "\uff12\uff10\uff12\uff10", "\u0662\u0660\u0662\u0660-\u0660\u0661-\u0660\u0661", "%2020", "%%", "%",
        "2020\u5e7401\u670801\u65e5", "1:2", " 1", "1 ", "a\u02bcb", "2020-01-01'T'12", "2020-01-01\u02bcT\u02bc12",
        "\U0001d7ce\U0001d7cf", "2020-01-01T12:00:00+0000", "2020-01-01T12:00:00Z",
    ]
    return out


RAND_DIRECTIVES = ["%Y", "%m", "%d", "%H", "%M", "%S", "%f", "%z", "%j", "%U", "%W", "%w", "%u", "%a", "%A",
                   "%b", "%B", "%p", "%I", "%y", "%G", "%V", "%%", "%Od", "%Om", "%OH", "%c", "%x", "%X"]
RAND_SEPS = ["", "-", ":", " ", "  ", "/", ".", "T", ",", "'", "\u00e9", "x", "\t"]


def gen_strptime():
    w = Writer("strptime")
    for _ in range(150):
        toks = []
        for _ in range(R.randint(1, 5)):
            toks.append(R.choice(RAND_DIRECTIVES))
            toks.append(R.choice(RAND_SEPS))
        STRPTIME_FORMATS.append("".join(toks))
    for fmt in STRPTIME_FORMATS:
        for s in strptime_samples(fmt):
            if has_surrogate(s):
                continue
            try:
                v = dt.datetime.strptime(s, fmt)
                w.write({"in": s, "fmt": fmt, "kind": "ok", "v": dt_tuple(v)}, key=(s, fmt))
            except ValueError as e:
                w.write({"in": s, "fmt": fmt, "kind": "Value"}, key=(s, fmt))
            except re.error:
                w.write({"in": s, "fmt": fmt, "kind": "re.error"}, key=(s, fmt))
    w.close()


STRFTIME_FORMATS = [
    "%Y-%m-%d", "%Y-%m-%dT%H:%M:%S.%f%z", "%a %A %b %B %h", "%d %e %j %m %y %Y", "%H %I %k %l %M %S %p",
    "%w %u %U %W %V %G", "%z %:z %Z", "%D %F %T %R %r", "%C", "%n%t%%", "%f", "literal text {} \u00e9",
    "%c", "%x", "%X", "%Q", "%", "%Ez", "%:x", "%s",
]


def gen_strftime():
    w = Writer("strftime")
    dts = [rand_datetime() for _ in range(1500)]
    dts += [dt.datetime(y, m, d) for y in (1, 999, 1000, 2004, 2020, 2021, 9999) for m, d in ((1, 1), (1, 4), (12, 28), (12, 31))]
    for d in dts:
        for fmt in STRFTIME_FORMATS:
            try:
                out = d.strftime(fmt)
            except Exception as e:
                out = None
            w.write({"v": dt_tuple(d), "fmt": fmt, "out": out})
    w.close()


# ---------------------------------------------------------------- numbers


def float_bits(x):
    return "%016x" % struct.unpack("<Q", struct.pack("<d", x))[0]


def gen_numbers():
    w = Writer("float_repr")
    vals = [0.0, -0.0, 1.0, 0.1, 1e16, 1e15, 9999999999999998.0, 1e17, 1e-4, 1e-5, 0.0001234, 1.5e-7,
            123456789012345680.0, math.inf, -math.inf, math.nan, 5e-324, 2.2250738585072014e-308,
            1.7976931348623157e308, 0.3, 2.0 / 3, 1 / 3, 100.0, 1e22, 1e23, 9.999999999999999e22]
    for _ in range(20000):
        k = R.random()
        if k < 0.5:
            vals.append(struct.unpack("<d", struct.pack("<Q", R.getrandbits(64)))[0])
        elif k < 0.8:
            vals.append(R.uniform(-1e6, 1e6))
        else:
            vals.append(R.randint(-10 ** 18, 10 ** 18) / 10 ** R.randint(0, 25))
    # exact-tie territory: magnitudes where the double spacing exceeds one decimal ulp
    for _ in range(20000):
        j = R.randint(1, 12)
        k = R.randint(2 ** 49, 2 ** 60)
        v = k / 2 ** j
        vals.append(v if R.random() < 0.5 else -v)
    for _ in range(3000):
        vals.append(float(R.randint(2 ** 53, 2 ** 70)))
        vals.append(R.randint(1, 10 ** 17) * 10.0 ** R.randint(-30, 30))
    for v in vals:
        w.write({"bits": float_bits(v), "out": repr(v)}, key=float_bits(v))
    w.close()

    w = Writer("parse_float")
    corpus = ["", " ", "1", "-1", "+1", "1.", ".1", ".", "1e5", "1E5", "1e+5", "1e-5", "1e", "e1", "1.e5",
              ".e5", "inf", "-inf", "+inf", "Infinity", "INFINITY", "infinit", "nan", "-nan", "+NaN", "nan(1)",
              "1_0", "1__0", "_1", "1_", "1_.5", "1._5", "1.5_", "1e1_0", "1e_1", "1_e1", "0x10", "1d5",
              "\u0661.\u0665", "\u0661\u066b\u0665", "\u00a01.5\u3000", "\x1c1", "1\x1f", "\x0b1", "\x851",
              "1.5\x00", "1 0", "--1", "+-1", "1e400", "-1e400", "1e-400", "4.9e-324", "2.4703282292062328e-324",
              "2.4703282292062327e-324", "0001", "00.5", "1" * 400, "0." + "0" * 400 + "1",
              "9007199254740993", "1.00000000000000011102230246251565404236316680908203125",
              "\uff11.\uff15", "\U0001d7cf.5", "\u00b2", "1\u00e9"]
    for _ in range(6000):
        k = R.random()
        if k < 0.4:
            corpus.append(repr(struct.unpack("<d", struct.pack("<Q", R.getrandbits(64)))[0]))
        elif k < 0.6:
            corpus.append(mutate(repr(R.uniform(-1e5, 1e5))))
        elif k < 0.8:
            corpus.append(mutate(R.choice(corpus[:70])))
        else:
            corpus.append("".join(R.choice("0123456789._eE+- \u0663") for _ in range(R.randint(0, 10))))
    for s in corpus:
        if has_surrogate(s):
            continue
        try:
            v = float(s)
            w.write({"in": s, "bits": None if math.isnan(v) else float_bits(v), "nan": math.isnan(v)}, key=s)
        except ValueError:
            w.write({"in": s, "err": True}, key=s)
    w.close()

    w = Writer("parse_int")
    corpus = ["", " ", "0", "-0", "+0", "00", "0_0", "1_000", "1__0", "_1", "1_", "+ 1", "1\x00", "\u0661",
              "\u0663\u0663", "\uff15", "\u00b2", " 1 ", "\u30001\u3000", "\x1c1", "1\x85", "0x10", "1e3",
              "1.0", "170141183460469231731687303715884105727", "170141183460469231731687303715884105728",
              "-170141183460469231731687303715884105728", "-170141183460469231731687303715884105729",
              "1" * 4300, "1" * 4301, "0" * 4301, "_".join("1" * 4300), "9" * 50]
    for _ in range(4000):
        k = R.random()
        if k < 0.5:
            corpus.append(str(R.randint(-10 ** R.randint(1, 45), 10 ** R.randint(1, 45))))
        else:
            corpus.append(mutate(str(R.randint(-10 ** 6, 10 ** 6))))
    for s in corpus:
        if has_surrogate(s):
            continue
        try:
            v = int(s)
            if -(2 ** 127) <= v < 2 ** 127:
                w.write({"in": s, "v": str(v)}, key=s)
            else:
                w.write({"in": s, "big": True}, key=s)
        except ValueError:
            w.write({"in": s, "err": True}, key=s)
    w.close()


# ---------------------------------------------------------------- errors


def enc(m):
    if m is None:
        return None
    if isinstance(m, str):
        return {"s": m}
    if isinstance(m, list):
        return {"l": [enc(x) for x in m]}
    assert isinstance(m, dict)
    return {"d": [[{"i": k} if isinstance(k, int) else {"n": k}, enc(v)] for k, v in m.items()]}


def rand_msg(depth=0):
    k = R.random()
    if depth > 2 or k < 0.35:
        return R.choice(["", "a", "b", "Missing data.", "Not a valid integer."])
    if k < 0.65:
        return [rand_msg(depth + 1) for _ in range(R.randint(0, 3))]
    keys = ["_schema", "x", "y", 0, 1, "0"]
    d = {}
    for _ in range(R.randint(0, 3)):
        d[R.choice(keys)] = rand_msg(depth + 1)
    return d


def gen_errors():
    import copy

    w = Writer("merge_errors")
    for _ in range(6000):
        a = R.choice([None, rand_msg(), rand_msg()])
        b = R.choice([None, rand_msg(), rand_msg()])
        ea, eb = enc(a), enc(b)
        out = merge_errors(copy.deepcopy(a), copy.deepcopy(b))
        w.write({"a": ea, "b": eb, "out": enc(out)})
    w.close()

    w = Writer("error_store")
    for _ in range(3000):
        st = ErrorStore()
        calls = []
        for _ in range(R.randint(1, 6)):
            msg = rand_msg()
            field = R.choice(["_schema", "x", "y", "_schema"])
            index = R.choice([None, None, 0, 1, 2])
            calls.append([enc(msg), field, index])
            st.store_error(copy.deepcopy(msg), field, index)
        w.write({"calls": calls, "out": enc(st.errors)})
    w.close()


# ---------------------------------------------------------------- pyformat


class V:
    def __init__(self, name):
        self.name = name

    def __format__(self, spec):
        return "[%s|%s]" % (self.name, spec)

    def __str__(self):
        return "S" + self.name

    def __repr__(self):
        return "R" + self.name


def gen_pyformat():
    w = Writer("pyformat")
    names = ["input", "min", "max", "a", "b", "x_1", "\u00e9"]
    atoms = ["{input}", "{min}", "{max}", "{a}", "{b!r}", "{b!s}", "{b!a}", "{b!x}", "{a:>5}", "{a:{b}}",
             "{a:{b:{a}}}", "{missing}", "{}", "{0}", "{\u0661}", "{{", "}}", "{", "}", "{a!}", "{a!r",
             "{a!rx}", "{a[}", "{ a }", "{a:}", "{a:}}", "{a!r:}", "{9999999999999999999}", "text ", "\u00e9",
             "{\u00e9}", "{a:{{}}}", "{a!s:{b}}", "!", ":", "{:}", "{!r}", "{a:{}}"]
    corpus = ["", "plain", "Not a valid URL.", "{input} is bad", "Must be {min} - {max}."]
    for _ in range(5000):
        corpus.append("".join(R.choice(atoms) for _ in range(R.randint(1, 4))))
    for _ in range(1000):
        corpus.append(mutate(R.choice(corpus)))
    kw = {n: V(n) for n in names}
    for t in corpus:
        if has_surrogate(t):
            continue
        try:
            out = t.format(**kw)
            rec = {"tpl": t, "out": out}
        except KeyError:
            rec = {"tpl": t, "err": "MissingKey"}
        except IndexError:
            rec = {"tpl": t, "err": "MissingKey"}
        except ValueError:
            rec = {"tpl": t, "err": "Malformed"}
        except Exception as e:
            rec = {"tpl": t, "err": "Other:" + type(e).__name__}
        w.write(rec, key=t)
    w.close()


if __name__ == "__main__":
    gen_uuid()
    gen_ip()
    gen_url()
    gen_email()
    gen_iso()
    gen_rfc822()
    gen_timestamp()
    gen_strptime()
    gen_strftime()
    gen_numbers()
    gen_errors()
    gen_pyformat()
