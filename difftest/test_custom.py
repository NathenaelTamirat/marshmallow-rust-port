"""Extension points: custom Field subclasses (overriding _serialize/_deserialize/
_validate/deserialize/serialize/get_value/_validate_missing; class-attribute-only
subclasses), Method/Function fields, experimental Context, Constant, Enum, custom
Schema subclasses overriding orchestration methods."""

from __future__ import annotations

import harness
import values as V


def sc_custom_field_overrides(m):
    class Upper(m.fields.Field):
        def _serialize(self, value, attr, obj, **kwargs):
            m.rec("Upper._serialize", value, attr, sorted(kwargs))
            return None if value is None else str(value).upper()

        def _deserialize(self, value, attr, data, **kwargs):
            m.rec("Upper._deserialize", value, attr, sorted(kwargs))
            if not isinstance(value, str):
                raise self.make_error("invalid_str", got=type(value).__name__)
            return value.lower()

        default_error_messages = {"invalid_str": "Need str, got {got}"}

    class Validating(m.fields.Integer):
        def _validate(self, value):
            m.rec("Validating._validate", value)
            super()._validate(value)
            if value == 7:
                raise m.ValidationError("seven")

    class Deser(m.fields.Field):
        def deserialize(self, value, attr=None, data=None, **kwargs):
            m.rec("Deser.deserialize", value, attr, sorted(kwargs))
            return ("wrapped", value)

    class Ser(m.fields.Field):
        def serialize(self, attr, obj, accessor=None, **kwargs):
            m.rec("Ser.serialize", attr)
            return "S"

    class GV(m.fields.Field):
        def get_value(self, obj, attr, accessor=None, default=m.missing):
            m.rec("GV.get_value", attr)
            return "gv:" + attr

    class VM(m.fields.Field):
        def _validate_missing(self, value):
            m.rec("VM._validate_missing", value)
            if value is None:
                raise m.ValidationError("custom null")

    class BadKey(m.fields.Field):
        def _deserialize(self, value, attr, data, **kwargs):
            raise self.make_error("nonexistent_key")

    class S(m.Schema):
        up = Upper(data_key="UP")
        val = Validating(validate=m.validate.Range(0, 10))
        de = Deser()
        se = Ser()
        gv = GV()
        vm = VM(required=True)
        bk = BadKey()

    s = S()
    return [
        s.dump({"up": "abc", "val": 3, "de": 1, "se": 2, "gv": 3, "vm": 4}),
        m.capture(s.load, {"UP": "ABC", "val": 7, "de": 9, "vm": 1}),
        m.capture(s.load, {"UP": 5, "val": 11, "vm": None}),
        m.capture(s.load, {}),
        m.capture(s.load, {"bk": 1, "vm": 1}),
        m.capture(S(many=True).load, [{"UP": "Q", "vm": 0}, {"UP": 1}]),
        m.log[:],
    ]


def sc_class_attr_only_subclasses(m):
    class YesNo(m.fields.Boolean):
        truthy = {"yes"}
        falsy = {"no"}

    class LooseBool(m.fields.Boolean):
        truthy = set()

    class MyInt(m.fields.Integer):
        default_error_messages = {"invalid": "MyInt says {input!r} is not int"}

    class MyStr(m.fields.String):
        default_error_messages = {"invalid": "MyStr invalid", "null": "MyStr null"}

    class Hourly(m.fields.TimeDelta):
        pass

    class MyDT(m.fields.DateTime):
        DEFAULT_FORMAT = "%Y"
        SERIALIZATION_FUNCS = {**m.fields.DateTime.SERIALIZATION_FUNCS, "year": lambda d: d.year}
        DESERIALIZATION_FUNCS = {**m.fields.DateTime.DESERIALIZATION_FUNCS, "year": lambda s: V.DT_NAIVE}

    class NoCheck(m.fields.Field):
        _CHECK_ATTRIBUTE = False

        def _serialize(self, value, attr, obj, **kwargs):
            return ("nocheck", value)

    class MyIPv4(m.fields.IP):
        DESERIALIZATION_CLASS = __import__("ipaddress").IPv4Address

    class S(m.Schema):
        yn = YesNo()
        lb = LooseBool()
        mi = MyInt()
        ms = MyStr()
        h = Hourly("hours")
        mdt = MyDT()
        mdt2 = MyDT(format="year")
        nc = NoCheck()
        ip = MyIPv4()

    s = S()
    return [
        s.dump({"yn": True, "mi": 3, "ms": "x", "h": V.TD, "mdt": V.DT_NAIVE, "mdt2": V.DT_UTC, "ip": None}),
        m.capture(s.load, {"yn": "yes", "lb": "anything", "mi": "z", "ms": 1, "h": 1.5, "mdt": "2020",
                           "mdt2": "whatever", "ip": "::1"}),
        m.capture(s.load, {"yn": "true", "lb": 0, "ms": None, "mdt": "20x", "ip": "1.2.3.4"}),
    ]


def sc_method_fields(m):
    class S(m.Schema):
        full = m.fields.Method("get_full")
        both = m.fields.Method("get_full", "parse")
        de_only = m.fields.Method(deserialize="parse")
        none = m.fields.Method()
        raising = m.fields.Method("boom")
        returns_missing = m.fields.Method("give_missing")
        with_key = m.fields.Method("get_full", data_key="FULL")
        validated = m.fields.Method(deserialize="parse", validate=m.validate.Length(max=3))

        def get_full(self, obj):
            m.rec("get_full", type(obj).__name__)
            return f"{obj['first']} {obj['last']}"

        def parse(self, value):
            m.rec("parse", value)
            if value == "bad":
                raise m.ValidationError("parse failed")
            return value.upper() if isinstance(value, str) else value

        def boom(self, obj):
            raise KeyError("boom")

        def give_missing(self, obj):
            return m.missing

    def not_callable():
        class T(m.Schema):
            f = m.fields.Method("attr")
            attr = 5

        return T()

    def nonexistent():
        class T(m.Schema):
            f = m.fields.Method("nope")

        return T()

    s = S(exclude=("raising",))
    return [
        s.dump({"first": "a", "last": "b"}),
        m.capture(S().dump, {"first": "a", "last": "b"}),
        m.capture(s.load, {"both": "x", "de_only": "y", "none": 3, "validated": "abcd", "full": "q"}),
        m.capture(s.load, {"both": "bad", "de_only": "bad"}),
        m.capture(s.load, {"none": "n"}),
        m.capture(not_callable),
        m.capture(nonexistent),
        [(k, f.dump_only, f.load_only) for k, f in S().fields.items()],
    ]


def sc_function_fields(m):
    class S(m.Schema):
        f = m.fields.Function(lambda obj: obj["a"] * 2)
        both = m.fields.Function(lambda obj: "s", lambda v: ("d", v))
        de = m.fields.Function(deserialize=lambda v: int(v))
        raising = m.fields.Function(lambda obj: obj["missing_key"])
        vraise = m.fields.Function(deserialize=lambda v: (_ for _ in ()).throw(m.ValidationError("bad fn")))
        ret_missing = m.fields.Function(lambda obj: m.missing)
        none_ = m.fields.Function(lambda obj: None, allow_none=False)

    s = S(exclude=("raising",))
    return [
        s.dump({"a": 2}),
        m.capture(S().dump, {"a": 2}),
        m.capture(s.load, {"both": 1, "de": "5", "vraise": 1}),
        m.capture(s.load, {"de": "x"}),
        [(k, f.dump_only, f.load_only) for k, f in S().fields.items()],
    ]


def sc_context(m):
    Ctx = m.Context

    class S(m.Schema):
        suffixed = m.fields.Function(lambda obj: obj["name"] + Ctx.get()["suffix"])
        meth = m.fields.Method("get_m", "load_m")
        default_ctx = m.fields.Function(lambda obj: Ctx.get("no-ctx"))

        def get_m(self, obj):
            return Ctx.get({}).get("m", "none")

        def load_m(self, value):
            return (value, Ctx.get(None))

        @m.post_load
        def pl(self, data, **kw):
            data["ctx"] = Ctx.get("no-ctx")
            return data

        @m.pre_dump
        def pd(self, obj, **kw):
            m.rec("pre_dump ctx", Ctx.get("none"))
            return obj

    s = S()
    out = [m.capture(s.dump, {"name": "x"})]
    with Ctx({"suffix": "!", "m": "M"}) as c:
        out.append(s.dump({"name": "x"}))
        out.append(s.load({"meth": 1}))
        with Ctx({"suffix": "?"}):
            out.append(m.capture(s.dump, {"name": "y"}))
        out.append(s.dump({"name": "z"}))
        out.append(c.context)
    out.append(s.load({"meth": 2}))
    out.append(m.capture(Ctx.get))
    return out


def sc_context_threads(m):
    import threading

    Ctx = m.Context

    class S(m.Schema):
        v = m.fields.Function(lambda obj: Ctx.get())

    results = {}

    def worker(i):
        with Ctx(i):
            results[i] = S().dump({})

    ts = [threading.Thread(target=worker, args=(i,)) for i in range(8)]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    return sorted(results.items())


def sc_enum_fields(m):
    class S(m.Schema):
        by_name = m.fields.Enum(V.Color)
        by_value = m.fields.Enum(V.Color, by_value=True)
        by_value_str = m.fields.Enum(V.Shade, by_value=m.fields.String)
        by_value_int = m.fields.Enum(V.Level, by_value=m.fields.Integer(strict=True))
        nullish = m.fields.Enum(V.Nullish, by_value=True)
        nullish_name = m.fields.Enum(V.Nullish)

    s = S()
    return [
        s.dump({"by_name": V.Color.red, "by_value": V.Color.blue, "by_value_str": V.Shade.light,
                "by_value_int": V.Level.high, "nullish": V.Nullish.nothing, "nullish_name": None}),
        s.load({"by_name": "green", "by_value": 3, "by_value_str": "D", "by_value_int": 1, "nullish": None,
                "nullish_name": "something"}),
        m.capture(s.load, {"by_name": "GREEN", "by_value": "3", "by_value_str": 5, "by_value_int": "1",
                           "nullish": "x", "nullish_name": None}),
        m.capture(s.load, {"by_name": V.Color.red, "by_value": V.Shade.dark}),
        m.capture(s.dump, {"by_name": "red"}),
        m.capture(s.dump, {"by_value": 1}),
        [(k, getattr(f, "choices_text", None), f.allow_none) for k, f in s.fields.items()],
    ]


def sc_constant(m):
    class S(m.Schema):
        c = m.fields.Constant("C")
        n = m.fields.Constant(None)
        req = m.fields.Constant(1, required=True)
        dk = m.fields.Constant([1], data_key="DK")
        an = m.fields.Constant(5, allow_none=False)

    s = S()
    return [
        s.dump({}),
        s.dump({"c": "ignored"}),
        s.load({}),
        m.capture(s.load, {"c": "other", "n": 5, "DK": None}),
        s.load({"c": "other", "n": 5, "DK": 3}),
        m.capture(s.load, {"c": None, "an": None, "req": None}),
        s.dump(None),
    ]


def sc_orchestration_overrides(m):
    class S(m.Schema):
        a = m.fields.Int()

        def _serialize(self, obj, *, many=False):
            m.rec("_serialize", many)
            res = super()._serialize(obj, many=many)
            if isinstance(res, dict):
                res["extra"] = True
            return res

        def _deserialize(self, data, **kwargs):
            m.rec("_deserialize", sorted(kwargs))
            return super()._deserialize(data, **kwargs)

        def _invoke_field_validators(self, **kwargs):
            m.rec("_invoke_field_validators")
            return super()._invoke_field_validators(**kwargs)

    class T(m.Schema):
        a = m.fields.Int()

        @staticmethod
        def _call_and_store(getter_func, data, *, field_name, error_store, index=None):
            m.rec("_call_and_store", field_name, index)
            return m.Schema._call_and_store(getter_func, data, field_name=field_name, error_store=error_store,
                                            index=index)

    return [
        S().dump({"a": 1}),
        S(many=True).dump([{"a": 1}]),
        m.capture(S().load, {"a": "x"}),
        S(many=True).load([{"a": 1}]),
        m.capture(T().load, {"a": "1"}),
        m.capture(T(many=True).load, [{"a": "x"}]),
    ]


def sc_custom_field_container_inner(m):
    class Doubler(m.fields.Integer):
        def _serialize(self, value, attr, obj, **kwargs):
            return None if value is None else value * 2

        def _deserialize(self, value, attr, data, **kwargs):
            return super()._deserialize(value, attr, data, **kwargs) // 2

    class S(m.Schema):
        lst = m.fields.List(Doubler())
        tup = m.fields.Tuple((Doubler(), m.fields.Int()))
        dct = m.fields.Dict(keys=Doubler(), values=Doubler())

    s = S()
    return [
        s.dump({"lst": [1, 2], "tup": (3, 4), "dct": {5: 6}}),
        s.load({"lst": [2, "4"], "tup": [6, 4], "dct": {"10": 12}}),
        m.capture(s.load, {"lst": ["x"], "dct": {"k": "v"}}),
    ]


def sc_field_bind_to_schema_hooks(m):
    class Tracking(m.fields.Str):
        def _bind_to_schema(self, field_name, parent):
            m.rec("bind", field_name, type(parent).__name__)
            super()._bind_to_schema(field_name, parent)

    class S(m.Schema):
        t = Tracking()
        lt = m.fields.List(Tracking())
        tt = m.fields.Tuple((Tracking(),))
        dt_ = m.fields.Dict(keys=Tracking(), values=Tracking())

    s = S()
    return [
        s.dump({"t": "a", "lt": ["b"], "tt": ("c",), "dt_": {"k": "v"}}),
        (s.fields["lt"].inner.parent is s.fields["lt"], s.fields["lt"].inner.root is s,
         s.fields["lt"].inner.name),
        (s.fields["tt"].tuple_fields[0].name, s.fields["dt_"].key_field.name, s.fields["dt_"].value_field.root is s),
    ]


# --- instance layout / copying / pickling of Schema objects -------------------------------
# (Python-object model behaviours a native cache must not disturb.)


class _Slotted:
    __slots__ = ("x",)


def sc_schema_mixin_with_slotted_base(m):
    def make():
        class Mixed(m.Schema, _Slotted):
            a = m.fields.Int()

        return Mixed().dump({"a": 1})

    return [m.capture(make)]


def sc_schema_instance_state_protocol(m):
    class S(m.Schema):
        a = m.fields.Int()

    s = S()
    s.dump({"a": 1})
    st = s.__getstate__()
    return [
        type(st).__name__,
        sorted(st) if isinstance(st, dict) else [type(x).__name__ for x in st],
        sorted(vars(s)),
        hasattr(S, "__slots__"),
        m.capture(lambda: s.__reduce_ex__(2)[0].__name__),
    ]


def sc_schema_copy_pickle_roundtrip(m):
    import copy
    import pickle

    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str()

    s = S()
    s.dump({"a": 1, "b": "x"})
    c = copy.copy(s)
    c.dump_fields = {"a": c.dump_fields["a"]}  # copy shares dicts by reference until rebound
    d = copy.deepcopy(s)
    d.dump_fields.pop("b")
    out = [c.dump({"a": 1, "b": "x"}), s.dump({"a": 1, "b": "x"}), d.dump({"a": 2, "b": "y"}), s.dump({"a": 2, "b": "y"})]
    p = m.capture(lambda: pickle.loads(pickle.dumps(S())).dump({"a": 3, "b": "z"}))
    out.append(p)
    return out


def sc_validation_error_object_protocol(m):
    """str/repr/pickle/copy/attributes of ValidationErrors produced by load/validate."""
    import copy
    import pickle

    class Inner(m.Schema):
        x = m.fields.Int(required=True)

    class S(m.Schema):
        a = m.fields.Int()
        n = m.fields.Nested(Inner)
        l = m.fields.List(m.fields.Int())

    out = []
    for inp, kw in (({"a": "x", "n": {}, "l": [1, "y"]}, {}), ([{"a": "x"}, {"a": 1}], {"many": True}), ("notadict", {})):
        try:
            S(**kw).load(inp)
        except m.ValidationError as e:
            out.append((str(e), repr(e), e.args, e.messages, e.valid_data, e.data, e.field_name, e.kwargs,
                        type(e.messages).__name__, e.normalized_messages()))
            e2 = pickle.loads(pickle.dumps(e))
            out.append((type(e2).__name__, e2.args, e2.messages, e2.field_name))
            e3 = copy.copy(e)
            out.append((e3.messages, e3.valid_data))
            out.append(sorted(k for k in vars(e) if not k.startswith("__")))
    return out


test_scenario = harness.collect(globals())
