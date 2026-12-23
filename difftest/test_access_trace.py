"""Protocol-level tracing: every dunder/protocol call marshmallow makes on user objects is
recorded in the side-effect log and compared (order and count), not just the results.

A native engine is tempted to take C fast paths (PyDict_GetItem on dict subclasses,
PyList iteration on list subclasses, skipping __hash__/__eq__ in set membership, calling
getattr twice, caching values...). Any such shortcut changes which user code runs, which is
observable. These scenarios make it visible.
"""

from __future__ import annotations

import collections.abc
import decimal

import harness


def _tracer(m):
    def t(*items):
        m.rec(*items)

    return t


def _make_classes(m):
    t = _tracer(m)

    class TDict(dict):
        def __getitem__(self, k):
            t("getitem", k)
            return super().__getitem__(k)

        def get(self, k, default=None):
            t("get", k)
            return super().get(k, default)

        def __contains__(self, k):
            t("contains", k)
            return super().__contains__(k)

        def __iter__(self):
            t("iter")
            return super().__iter__()

        def keys(self):
            t("keys")
            return super().keys()

        def items(self):
            t("items")
            return super().items()

        def __len__(self):
            t("len")
            return super().__len__()

    class TMapping(collections.abc.Mapping):
        def __init__(self, d):
            self._d = d

        def __getitem__(self, k):
            t("M.getitem", k)
            return self._d[k]

        def __iter__(self):
            t("M.iter")
            return iter(self._d)

        def __len__(self):
            t("M.len")
            return len(self._d)

    class TObj:
        def __init__(self, **kw):
            object.__setattr__(self, "_kw", kw)

        def __getattr__(self, name):
            t("getattr", name)
            try:
                return self._kw[name]
            except KeyError:
                raise AttributeError(name) from None

    class TProp:
        def __init__(self, a, b):
            self._a, self._b = a, b

        @property
        def a(self):
            t("prop a")
            return self._a

        @property
        def b(self):
            t("prop b")
            return self._b

    class TList(list):
        def __iter__(self):
            t("L.iter")
            return super().__iter__()

        def __len__(self):
            t("L.len")
            return super().__len__()

        def __getitem__(self, i):
            t("L.getitem", i)
            return super().__getitem__(i)

    class TVal:
        """A value whose conversions are all traced."""

        def __init__(self, v):
            self.v = v

        def __str__(self):
            t("str")
            return str(self.v)

        def __repr__(self):
            t("repr")
            return f"TVal({self.v!r})"

        def __int__(self):
            t("int")
            return int(self.v)

        def __index__(self):
            t("index")
            return int(self.v)

        def __float__(self):
            t("float")
            return float(self.v)

        def __hash__(self):
            t("hash")
            return hash(self.v)

        def __eq__(self, other):
            t("eq", type(other).__name__)
            return self.v == other

        def __bool__(self):
            t("bool")
            return bool(self.v)

        def __format__(self, spec):
            t("format", spec)
            return format(self.v, spec)

    return TDict, TMapping, TObj, TProp, TList, TVal


def _schema(m):
    class Inner(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str()
        c = m.fields.Nested(Inner)
        d = m.fields.List(m.fields.Int())
        e = m.fields.Str(data_key="E", attribute="ee")
        f = m.fields.Pluck(Inner, "x")

    return S


def sc_trace_dump_sources(m):
    TDict, TMapping, TObj, TProp, TList, TVal = _make_classes(m)
    S = _schema(m)
    s = S()
    out = []
    payload = {"a": 1, "b": "s", "c": {"x": 2}, "d": [1, 2], "ee": "e", "f": {"x": 3}}
    m.rec("--- TDict")
    out.append(m.capture(s.dump, TDict(payload)))
    m.rec("--- TMapping")
    out.append(m.capture(s.dump, TMapping(payload)))
    m.rec("--- TObj")
    out.append(m.capture(s.dump, TObj(**payload)))
    m.rec("--- TObj missing attrs")
    out.append(m.capture(s.dump, TObj(a=1)))
    m.rec("--- TProp")

    class P(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

    out.append(m.capture(P().dump, TProp(1, 2)))
    m.rec("--- many TList")
    out.append(m.capture(P(many=True).dump, TList([TProp(1, 2), TProp(3, 4)])))
    m.rec("--- nested TDict values")
    out.append(m.capture(s.dump, {"c": TDict({"x": 5}), "d": TList([1, 2]), "f": TDict({"x": 1})}))
    return out


def sc_trace_load_sources(m):
    TDict, TMapping, TObj, TProp, TList, TVal = _make_classes(m)
    S = _schema(m)
    out = []
    payload = {"a": 1, "b": "s", "c": {"x": 2}, "d": [1, 2], "E": "e", "zz": 0}
    for unknown in (m.EXCLUDE, m.INCLUDE, m.RAISE):
        m.rec(f"--- TDict {unknown}")
        out.append(m.capture(S(unknown=unknown).load, TDict(payload)))
        m.rec(f"--- TMapping {unknown}")
        out.append(m.capture(S(unknown=unknown).load, TMapping(payload)))
    m.rec("--- partial")
    out.append(m.capture(S(partial=True).load, TDict({"a": 1})))
    m.rec("--- validate")
    out.append(m.capture(S().validate, TDict({"a": "x", "c": TDict({"x": "y"})})))
    m.rec("--- many TList")
    out.append(m.capture(S(many=True).load, TList([TDict({"a": 1}), TDict({"a": "bad"})])))
    m.rec("--- nested TList of TDict")
    out.append(m.capture(S().load, {"d": TList([1, "2", "x"]), "c": TDict({"x": "7"})}))
    return out


def sc_trace_value_conversions(m):
    TDict, TMapping, TObj, TProp, TList, TVal = _make_classes(m)

    class S(m.Schema):
        i = m.fields.Int()
        ist = m.fields.Int(strict=True)
        f = m.fields.Float()
        s = m.fields.Str()
        b = m.fields.Bool()
        d = m.fields.Decimal()
        r = m.fields.Raw()
        o = m.fields.Str(validate=m.validate.OneOf(["1", "2"]))
        n = m.fields.Int(validate=m.validate.Range(0, 10))
        e = m.fields.Email()
        l = m.fields.List(m.fields.Int(), validate=m.validate.Length(max=1))

    out = []
    for k in ("i", "ist", "f", "s", "b", "d", "r", "o", "n", "e", "l"):
        for v in (1, "1", 0):
            m.rec(f"--- load {k} {v!r}")
            out.append(m.capture(S().load, {k: TVal(v)}))
            m.rec(f"--- dump {k} {v!r}")
            out.append(m.capture(S().dump, {k: TVal(v)}))
    m.rec("--- decimal dump")
    out.append(m.capture(S().dump, {"d": decimal.Decimal("1.5")}))
    return out


def sc_trace_identity_through_hooks(m):
    TDict, TMapping, TObj, TProp, TList, TVal = _make_classes(m)
    seen = {}

    class S(m.Schema):
        a = m.fields.Int()
        meth = m.fields.Method("get_m", deserialize="load_m")
        fn = m.fields.Function(lambda obj, ctx=None: seen.setdefault("fn_obj", obj) is not None)

        @m.pre_load
        def pl(self, data, **kw):
            seen["pre_load_in"] = data
            return data

        @m.post_load(pass_original=True)
        def po(self, data, original, **kw):
            seen["post_load_data"] = data
            seen["post_load_original"] = original
            return data

        @m.validates_schema(pass_original=True)
        def vs(self, data, original_data, **kw):
            seen["vs_data"] = data
            seen["vs_original"] = original_data

        @m.pre_dump
        def pd(self, obj, **kw):
            seen["pre_dump_in"] = obj
            return obj

        @m.post_dump(pass_original=True)
        def pod(self, data, original, **kw):
            seen["post_dump_data"] = data
            seen["post_dump_original"] = original
            return data

        def get_m(self, obj):
            seen["method_obj"] = obj
            return 1

        def load_m(self, value):
            seen["method_value"] = value
            return value

    inp = TDict({"a": 1, "meth": [1]})
    loaded = S().load(inp)
    obj = TObj(a=1)
    dumped = S().dump(obj)
    return [
        seen["pre_load_in"] is inp,
        seen["post_load_original"] is inp,
        seen["vs_original"] is inp,
        seen["post_load_data"] is loaded,
        seen["vs_data"] is loaded,
        seen["method_value"] is inp.get("meth"),
        seen["pre_dump_in"] is obj,
        seen["method_obj"] is obj,
        seen["fn_obj"] is obj,
        seen["post_dump_data"] is dumped,
        seen["post_dump_original"] is obj,
        type(loaded).__name__,
        type(dumped).__name__,
    ]


test_scenario = harness.collect(globals())
