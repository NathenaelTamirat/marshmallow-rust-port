"""Malformed / adversarial inputs at schema level: every type at the top level of
load/dump/validate, mappings that are not dicts, objects raising from __getattr__/
__getitem__/__hash__/__eq__/__str__/__iter__, huge ints, special floats, negative and
overflowing timestamps, invalid utf-8, generators, sets, strings where lists expected."""

from __future__ import annotations

import collections
import decimal

import harness
import values as V


def _schema(m):
    class C(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        i = m.fields.Int()
        s = m.fields.Str()
        f = m.fields.Float()
        b = m.fields.Bool()
        d = m.fields.DateTime()
        l = m.fields.List(m.fields.Int())
        n = m.fields.Nested(C)
        nm = m.fields.Nested(C, many=True)
        dc = m.fields.Dict(keys=m.fields.Str(), values=m.fields.Int())

    return S


def sc_top_level_types(m):
    S = _schema(m)
    out = []
    for v in V.load_values():
        out.append(("load", m.capture(S().load, v)))
    for v in V.load_values():
        out.append(("load-many", m.capture(S(many=True).load, v)))
    for v in V.load_values():
        out.append(("validate", m.capture(S().validate, v)))
    for v in V.dump_values():
        out.append(("dump", m.capture(S().dump, v)))
    for v in V.dump_values():
        out.append(("dump-many", m.capture(S(many=True).dump, v)))
    return out


def sc_field_level_adversarial(m):
    S = _schema(m)
    out = []
    for v in V.load_values():
        for key in ("i", "s", "f", "b", "d", "l", "n", "nm", "dc"):
            out.append((key, m.capture(S().load, {key: v})))
    return out


class _BadMapping(collections.abc.Mapping):
    def __getitem__(self, k):
        raise RuntimeError("getitem boom")

    def __iter__(self):
        return iter(["i"])

    def __len__(self):
        return 1


class _BadIterMapping(collections.abc.Mapping):
    def __getitem__(self, k):
        return 1

    def __iter__(self):
        raise RuntimeError("iter boom")

    def __len__(self):
        return 1


class _GetOverride(dict):
    def get(self, key, default=None):
        return "overridden"


class _BadHash:
    def __hash__(self):
        raise RuntimeError("hash boom")

    def __repr__(self):
        return "BadHash()"


class _BadEq:
    def __hash__(self):
        return hash(1)

    def __eq__(self, other):
        raise RuntimeError("eq boom")

    def __repr__(self):
        return "BadEq()"


class _BadIter:
    def __iter__(self):
        raise RuntimeError("iter boom")

    def __repr__(self):
        return "BadIter()"


class _BadLen(list):
    def __len__(self):
        raise RuntimeError("len boom")


class _IntSub(int):
    pass


class _FloatSub(float):
    pass


class _StrSub(str):
    pass


def sc_weird_mappings(m):
    S = _schema(m)
    s = S()
    return [
        m.capture(s.load, _BadMapping()),
        m.capture(s.load, _BadIterMapping()),
        m.capture(s.load, _GetOverride(i=1)),
        m.capture(s.load, collections.defaultdict(int, i=1)),
        m.capture(s.load, collections.ChainMap({"i": 1}, {"s": "x"})),
        m.capture(s.load, collections.Counter(i=3)),
        m.capture(s.load, V.MyMapping({"i": 1, "zz": 2})),
        m.capture(s.load, V.MyMapping({"i": 1, "zz": 2}), unknown=m.INCLUDE),
        m.capture(s.load, {1: 2, (1, 2): 3, None: 4}),
        m.capture(s.load, {1: 2, (1, 2): 3, None: 4}, unknown=m.INCLUDE),
        m.capture(s.dump, _BadMapping()),
        m.capture(s.dump, V.RaisingGetattr()),
        m.capture(s.dump, V.RaisingGetitem()),
        m.capture(s.dump, _GetOverride(i=1)),
        m.capture(s.dump, collections.defaultdict(int)),
    ]


def sc_hostile_values(m):
    S = _schema(m)
    s = S()
    vals = [_BadHash(), _BadEq(), _BadIter(), _BadLen([1]), V.BadStr(), _IntSub(5), _FloatSub(1.5),
            _StrSub("abc"), _StrSub("1"), V.Unhashable(), bytearray(b"1"), memoryview(b"1"), 1 + 2j]
    out = []
    for v in vals:
        out.append((repr(type(v).__name__), m.capture(s.load, {k: v for k in ("i", "s", "f", "b", "d", "l", "dc")})))
        for k in ("i", "s", "f", "b", "d", "l", "n", "nm", "dc"):
            out.append((type(v).__name__, k, m.capture(s.load, {k: v})))
            out.append((type(v).__name__, k, "dump", m.capture(s.dump, {k: v})))
    return out


def sc_numbers_extreme(m):
    class S(m.Schema):
        i = m.fields.Int()
        ist = m.fields.Int(strict=True)
        f = m.fields.Float()
        fn = m.fields.Float(allow_nan=True)
        d = m.fields.Decimal()
        dp = m.fields.Decimal(places=2)
        td = m.fields.TimeDelta()
        tdm = m.fields.TimeDelta("microseconds")
        ts = m.fields.DateTime("timestamp")
        tsm = m.fields.DateTime("timestamp_ms")

    vals = [10**400, -(10**400), "1" * 5000, "9" * 4300, "9" * 4301, 2**1024, 1e308 * 10, -1e-320,
            "1e999999999", "-1e-999999999", decimal.Decimal("1e500"), decimal.Decimal("1e-999999999"),
            decimal.Decimal("-sNaN"), "0x10", "0b1", "1_0", "+5", "  -7\n", "٣", "1.0", 1.0000000001, 2.0,
            True, -1, -1.5, 1e20, 253402300800, 253402300799.999999, -62135596800, float("nan"), "nan",
            float("inf"), 999999999 * 86400, 10**18]
    out = []
    s = S()
    for v in vals:
        for k in S._declared_fields:
            out.append((k, m.capture(s.load, {k: v})))
            out.append((k, "dump", m.capture(s.dump, {k: v})))
    return out


def sc_invalid_utf8_and_bytes(m):
    class S(m.Schema):
        s = m.fields.Str()
        e = m.fields.Email()
        u = m.fields.Url()
        ip = m.fields.IP()
        uu = m.fields.UUID()
        l = m.fields.List(m.fields.Str())

    vals = [b"\xff", b"\xc3\x28", b"\xed\xa0\x80", b"ok", b"\x00", "ok".encode("utf-16"), b"127.0.0.1",
            b"\x12\x34\x56\x78" * 4, bytearray(b"\xff")]
    out = []
    for v in vals:
        out.append(m.capture(S().load, {"s": v, "e": v, "u": v, "ip": v, "uu": v, "l": [v]}))
        out.append(m.capture(S().dump, {"s": v, "ip": v, "uu": v, "l": [v]}))
    return out


def sc_collections_where_scalars_and_vice_versa(m):
    class S(m.Schema):
        l = m.fields.List(m.fields.Str())
        t = m.fields.Tuple((m.fields.Int(),))
        n = m.fields.Nested({"a": m.fields.Int()}, many=True)
        d = m.fields.Dict()

    out = []
    for v in ["abc", b"abc", {"a": 1}, {1, 2}, frozenset(), (x for x in "ab"), range(2), 5, None, True,
              collections.deque([1]), V.MyMapping({"a": 1}), _BadIter(), iter([1, 2])]:
        for k in ("l", "t", "n", "d"):
            out.append((k, type(v).__name__, m.capture(S().load, {k: v})))
    return out


def sc_partial_and_only_malformed_args(m):
    class S(m.Schema):
        a = m.fields.Int(required=True)

    return [
        m.capture(S().load, {}, partial="a"),
        m.capture(S().load, {}, partial=["a", 5]),
        m.capture(S().load, {}, partial=1),
        m.capture(S().load, {}, partial=0),
        m.capture(S().load, {}, partial=(x for x in ["a"])),
        m.capture(S().load, {}, partial={"a": 1}),
        m.capture(S(partial="a").load, {}),
        m.capture(S().load, {}, many="yes"),
        m.capture(S().load, [{}], many=[1]),
        m.capture(S().load, {"b": 1}, unknown=None),
        m.capture(S().load, {"b": 1}, unknown="INCLUDE"),
        m.capture(S().load, {"b": 1}, unknown=5),
        m.capture(S().dump, {"a": 1}, many="no"),
    ]


def sc_many_with_odd_iterables(m):
    import collections

    class S(m.Schema):
        a = m.fields.Int()
        l = m.fields.List(m.fields.Int())
        t = m.fields.Tuple((m.fields.Int(),))

    def gen():
        yield {"a": 1}
        yield {"a": "x"}

    out = []
    for name, mk in [
        ("generator", gen), ("tuple", lambda: ({"a": 1},)), ("set_of_frozen", lambda: {frozenset()}),
        ("dict_values", lambda: {"k": {"a": 1}}.values()), ("range", lambda: range(2)),
        ("deque", lambda: collections.deque([{"a": 1}])), ("str", lambda: "ab"), ("bytes", lambda: b"ab"),
        ("dict", lambda: {"a": 1}), ("iterator", lambda: iter([{"a": 1}])), ("empty_gen", lambda: (x for x in ())),
    ]:
        out.append((name, "dump", m.capture(S(many=True).dump, mk())))
        out.append((name, "load", m.capture(S(many=True).load, mk())))
        out.append((name, "validate", m.capture(S(many=True).validate, mk())))
        out.append((name, "list-field", m.capture(S().load, {"l": mk()})))
        out.append((name, "list-field-dump", m.capture(S().dump, {"l": mk()})))
        out.append((name, "tuple-field", m.capture(S().load, {"t": mk()})))
    return out


test_scenario = harness.collect(globals())
