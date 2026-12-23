"""Large payloads, wide schemas, deep nesting (incl. beyond the recursion limit, run in
isolated child processes so a native stack overflow cannot kill the session), and
unicode / odd strings."""

from __future__ import annotations

import pytest

import harness
import values as V


def _wide_schema(m, n):
    attrs = {}
    kinds = [
        lambda i: m.fields.Int(),
        lambda i: m.fields.Str(data_key=f"K{i}"),
        lambda i: m.fields.Float(allow_none=True),
        lambda i: m.fields.Bool(),
        lambda i: m.fields.DateTime(),
        lambda i: m.fields.List(m.fields.Int()),
        lambda i: m.fields.Decimal(as_string=True),
        lambda i: m.fields.UUID(),
    ]
    for i in range(n):
        attrs[f"f{i}"] = kinds[i % len(kinds)](i)
    return type("Wide", (m.Schema,), attrs)


def _wide_obj(n, bad=False):
    vals = [1, "s", 1.5, True, V.DT_UTC, [1, 2], 3, V.U]
    loadvals = [1, "s", 1.5, True, "2020-01-01T00:00:00", [1, 2], "3.10", str(V.U)]
    if bad:
        loadvals = ["x", 5, "y", "maybe", "notadate", ["z"], "nan", "nouuid"]
    dump = {f"f{i}": vals[i % 8] for i in range(n)}
    load = {(f"K{i}" if i % 8 == 1 else f"f{i}"): loadvals[i % 8] for i in range(n)}
    return dump, load


def sc_wide_2000_fields(m):
    S = _wide_schema(m, 2000)
    s = S()
    dump, load = _wide_obj(2000)
    _, bad = _wide_obj(2000, bad=True)
    return [s.dump(dump), s.load(load), m.capture(s.load, bad), s.validate(bad)]


@pytest.mark.slow
def test_large_list_100k():
    def sc(m):
        class Item(m.Schema):
            id = m.fields.Int()
            name = m.fields.Str()
            score = m.fields.Float()
            ok = m.fields.Bool()

        items = [{"id": i, "name": f"n{i}", "score": i / 7, "ok": i % 2 == 0} for i in range(100_000)]
        dumped = Item(many=True).dump(items)
        loaded = Item(many=True).load(dumped)
        bad = [dict(d, id="x" if i % 1000 == 0 else d["id"]) for i, d in enumerate(dumped)]
        return [dumped, loaded, m.capture(Item(many=True).load, bad)]

    harness.assert_same(sc)


@pytest.mark.slow
def test_large_containers():
    def sc(m):
        class S(m.Schema):
            ints = m.fields.List(m.fields.Int())
            d = m.fields.Dict(keys=m.fields.Str(), values=m.fields.Float())
            s = m.fields.Str()
            raw = m.fields.Raw()

        payload = {
            "ints": list(range(100_000)) + ["x"],
            "d": {f"k{i}": i for i in range(50_000)},
            "s": "€" * 1_000_000,
            "raw": [{"a": [1] * 100}] * 1000,
        }
        return [m.capture(S().load, payload), m.capture(S().dump, payload),
                S().dump({k: v for k, v in payload.items() if k != "ints"})]

    harness.assert_same(sc)


def _chain(m, depth):
    class Node(m.Schema):
        v = m.fields.Int()
        child = m.fields.Nested(lambda: Node(), allow_none=True)

    data = None
    for i in range(depth):
        data = {"v": i, "child": data}
    return Node, data


def _deep(m, depth):
    Node, data = _chain(m, depth)
    return [m.capture(Node().dump, data), m.capture(Node().load, data)]


def sc_deep_nesting_20(m):
    return _deep(m, 20)


def sc_deep_nesting_50(m):
    return _deep(m, 50)


def sc_deep_nested_lists_100(m):
    class S(m.Schema):
        r = m.fields.Raw()
        l = m.fields.List(m.fields.Raw())

    data = cur = []
    for _ in range(100):
        nxt = []
        cur.append(nxt)
        cur = nxt
    return [S().dump({"r": data, "l": data}), S().load({"r": data, "l": data})]


# --- deep recursion: isolated, compare exception TYPE only ---------------------------


def iso_deep_200(m):
    return _deep(m, 200)


def iso_deep_1000(m):
    return _deep(m, 1000)


def iso_deep_5000(m):
    return _deep(m, 5000)


def _chain_data(depth):
    data = None
    for i in range(depth):
        data = {"v": i, "child": data}
    return data


def _deep_oracle(depth):
    # Int() on ints and Nested(allow_none) on dicts are identity on both dump and load.
    d = _chain_data(depth)
    return [d, d]


def iso_deep_200_oracle(m):
    return _deep_oracle(200)


def iso_deep_1000_oracle(m):
    return _deep_oracle(1000)


def iso_deep_5000_oracle(m):
    return _deep_oracle(5000)


def _list_nested_data():
    nested = {}
    cur = nested
    for _ in range(3000):
        cur["l"] = [{}]
        cur = cur["l"][0]
    return nested


def iso_deep_list_nested_oracle(m):
    from harness import NO_ORACLE

    n = _list_nested_data()
    return [NO_ORACLE, n, n]


def iso_deep_list_nested(m):
    class S(m.Schema):
        l = m.fields.List(m.fields.Raw())

    lst = [[[]]]
    nested = {}
    cur = nested
    for _ in range(3000):
        cur["l"] = [{}]
        cur = cur["l"][0]

    class R(m.Schema):
        l = m.fields.List(m.fields.Nested(lambda: R()))

    return [S().load({"l": lst}), m.capture(R().load, nested), m.capture(R().dump, nested)]


@pytest.mark.parametrize("func", ["iso_deep_200", "iso_deep_1000", "iso_deep_5000", "iso_deep_list_nested"])
def test_deep_recursion_isolated(func):
    # deeper_than_reference_ok: see KNOWN_GAPS.md "recursion budget" -- a port success where
    # the reference only hit CPython's frame limit must equal the reference's unbounded value.
    harness.compare_isolated("test_stress", func, exc_args=False, exc_cause=False, deeper_than_reference_ok=True)


# --- unicode / odd strings ---------------------------------------------------------

ODD = ["", "\x00", "a\x00b", "\ud800", "\udfff", "\U0010ffff", "😀👍🏽", "e\u0301", "\u202e", "ß", "İ",
       "\n\r\t", " " * 10, "日本語", "مرحبا", "a" * 10_000, "\ufeff", "\x7f", "\\", "'\"",
       "%s%d{0}{x}", "{input}"]


def sc_unicode_values(m):
    class S(m.Schema):
        s = m.fields.Str()
        e = m.fields.Email()
        u = m.fields.Url()
        l = m.fields.List(m.fields.Str(validate=m.validate.Length(max=5)))
        r = m.fields.Str(validate=m.validate.Regexp(r"^\w*$"))
        o = m.fields.Str(validate=m.validate.OneOf(["ß", "日本語"]))
        d = m.fields.DateTime()
        i = m.fields.Int()

    s = S()
    out = []
    for x in ODD:
        out.append(m.capture(s.load, {k: x for k in ("s", "e", "u", "r", "o", "d", "i")} | {"l": [x]}))
        out.append(m.capture(s.dump, {"s": x, "l": [x]}))
        out.append(m.capture(lambda x=x: s.dumps({"s": x})))
    return out


def sc_unicode_keys(m):
    attrs = {}
    for i, k in enumerate(ODD[:-2]):
        attrs[f"f{i}"] = m.fields.Str(data_key=k) if k else m.fields.Str(data_key="")
    try:
        S = type("U", (m.Schema,), attrs)
        s = S()
    except Exception as e:  # noqa: BLE001
        return ("ctor", type(e).__name__, str(e))
    data = {k: k for k in ODD[:-2]}
    return [s.load(data), s.dump({f"f{i}": k for i, k in enumerate(ODD[:-2])}),
            m.capture(s.load, {**data, "\ud83d": 1, "über": 2}),
            m.capture(s.load, {**data, "über": 2}, unknown=m.INCLUDE)]


def sc_error_message_format_placeholders(m):
    class S(m.Schema):
        a = m.fields.Int(error_messages={"invalid": "{input} {missing_placeholder}"})
        b = m.fields.Int(error_messages={"invalid": "{{literal}} {input!r:>10}"})
        c = m.fields.Int(error_messages={"invalid": ["list", "msg"]})
        d = m.fields.Int(error_messages={"invalid": {"nested": "dict"}})
        e = m.fields.Int(error_messages={"invalid": b"bytes {input}"})
        f = m.fields.Int(error_messages={"required": "R {input}"}, required=True)

    return [m.capture(S().load, {"a": "x"}), m.capture(S().load, {"b": "x"}),
            m.capture(S().load, {"c": "x", "d": "y"}), m.capture(S().load, {"e": "x"}),
            m.capture(S().load, {"b": "x"})]


test_scenario = harness.collect(globals())
