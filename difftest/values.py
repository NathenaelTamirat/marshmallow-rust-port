"""Implementation-independent input values shared by scenario suites."""

from __future__ import annotations

import collections
import datetime as dt
import decimal
import enum
import ipaddress
import types
import uuid
import zoneinfo
from collections.abc import Mapping

CHICAGO = zoneinfo.ZoneInfo("America/Chicago")
PLUS3 = dt.timezone(dt.timedelta(hours=3), "PLUS3")


class Color(enum.Enum):
    red = 1
    green = 2
    blue = 3


class Shade(enum.Enum):
    light = "L"
    dark = "D"


class Nullish(enum.Enum):
    nothing = None
    something = "s"


class Level(enum.IntEnum):
    low = 1
    high = 2


class Obj:
    """Plain attribute bag."""

    def __init__(self, **kw):
        self.__dict__.update(kw)

    def __repr__(self):
        return f"Obj({self.__dict__!r})"


class RaisingGetattr:
    def __getattr__(self, name):
        raise RuntimeError(f"getattr boom {name}")


class RaisingGetitem:
    def __getitem__(self, key):
        raise ValueError(f"getitem boom {key}")


class KeyErrorGetitem:
    """__getitem__ raises KeyError -> falls back to getattr."""

    x = "from-attr"

    def __getitem__(self, key):
        raise KeyError(key)


class MyMapping(Mapping):
    """A Mapping that is not a dict."""

    def __init__(self, d):
        self._d = dict(d)

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)

    def __repr__(self):
        return f"MyMapping({self._d!r})"


class Unhashable:
    __hash__ = None  # type: ignore[assignment]

    def __eq__(self, other):
        return False

    def __repr__(self):
        return "Unhashable()"


class BadStr:
    def __str__(self):
        raise RuntimeError("str boom")

    def __repr__(self):
        return "BadStr()"


class Weird:
    def __repr__(self):
        return "Weird()"


DT_NAIVE = dt.datetime(2020, 2, 29, 13, 45, 30, 123456)
DT_UTC = dt.datetime(2020, 2, 29, 13, 45, 30, tzinfo=dt.UTC)
DT_CHI = dt.datetime(2021, 11, 7, 1, 30, tzinfo=CHICAGO, fold=1)
DT_PLUS3 = dt.datetime(1999, 12, 31, 23, 59, 59, 999999, tzinfo=PLUS3)
D = dt.date(2004, 2, 29)
T = dt.time(23, 59, 1, 500)
T_TZ = dt.time(1, 2, 3, tzinfo=PLUS3)
TD = dt.timedelta(days=2, seconds=3, microseconds=4)
U = uuid.UUID("12345678-1234-5678-1234-567812345678")


def huge_int():
    return 10**400


def load_values():
    """Adversarial + typical *load* inputs (fresh objects every call)."""
    return [
        None,
        True,
        False,
        0,
        1,
        -1,
        42,
        2**31,
        2**63,
        -(2**63) - 1,
        huge_int(),
        1.0,
        1.5,
        -0.0,
        1e308,
        5e-324,
        float("nan"),
        float("inf"),
        float("-inf"),
        decimal.Decimal("1.10"),
        decimal.Decimal("-0"),
        decimal.Decimal("NaN"),
        decimal.Decimal("sNaN"),
        decimal.Decimal("Infinity"),
        decimal.Decimal("1E+5"),
        "",
        " ",
        "abc",
        "0",
        "1",
        "-1",
        "42",
        " 42 ",
        "1.5",
        "1e3",
        "1_000",
        "nan",
        "inf",
        "-Infinity",
        "true",
        "True",
        "yes",
        "off",
        "t",
        "on",
        "N",
        "١٢٣",  # arabic-indic digits
        "²",
        "\x00",
        "😀",
        "e\u0301",
        "a" * 1000,
        "2020-02-29",
        "2020-02-29T13:45:30",
        "2020-02-29T13:45:30.123456+02:00",
        "2020-02-29T13:45:30Z",
        "2020-02-29 13:45",
        "29/02/2020",
        "Sat, 29 Feb 2020 13:45:30 -0000",
        "Sat, 29 Feb 2020 13:45:30 +0100",
        "13:45",
        "13:45:30.5",
        "25:00",
        "1582934400",
        "12345678-1234-5678-1234-567812345678",
        "{12345678-1234-5678-1234-567812345678}",
        "urn:uuid:12345678-1234-5678-1234-567812345678",
        "12345678123456781234567812345678",
        "127.0.0.1",
        "::1",
        "fe80::1%eth0",
        "2001:db8::/32",
        "10.0.0.1/24",
        "http://example.com",
        "https://user:pw@example.com:8080/p?q=1#f",
        "ftp://localhost",
        "file:///etc/passwd",
        "//example.com",
        "/relative/path",
        "example.com",
        "http://例え.テスト",
        "foo@bar.com",
        "foo@localhost",
        '"quoted"@example.com',
        "a@b",
        "a@[127.0.0.1]",
        "red",
        "RED",
        "blue",
        "L",
        b"",
        b"abc",
        b"\xff\xfe",
        b"0123456789abcdef",
        b"12345678-1234-5678-1234-567812345678",
        bytearray(b"ab"),
        [],
        [1, 2],
        ["a", "b"],
        [None],
        [[1], [2]],
        (1, "a"),
        (1,),
        (),
        {1, 2},
        frozenset({"a"}),
        {},
        {"a": 1},
        {"a": {"b": [1, {"c": None}]}},
        {1: "x"},
        collections.OrderedDict([("b", 1), ("a", 2)]),
        types.MappingProxyType({"k": "v"}),
        MyMapping({"k": 1}),
        DT_NAIVE,
        DT_UTC,
        DT_CHI,
        DT_PLUS3,
        D,
        T,
        T_TZ,
        TD,
        U,
        ipaddress.ip_address("10.1.2.3"),
        ipaddress.ip_address("2001:db8::1"),
        ipaddress.ip_interface("10.0.0.1/8"),
        Color.red,
        Shade.dark,
        Level.high,
        Obj(a=1),
        Weird(),
        Unhashable(),
        (x for x in range(3)),
        range(3),
    ]


def dump_values():
    """Values placed under the attribute for *dump* (fresh objects every call)."""
    return load_values()


def value_id(v) -> str:
    r = repr(v)
    return r if len(r) < 40 else r[:37] + "..."
