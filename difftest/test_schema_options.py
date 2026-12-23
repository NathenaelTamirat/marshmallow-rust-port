"""Schema-level options: required/allow_none/defaults, data_key/attribute, only/exclude,
load_only/dump_only, partial, unknown, many, index_errors, Meta options, from_dict,
class registry, dict_class, handle_error, get_attribute, dumps/loads/render_module,
validate(), on_bind_field, TYPE_MAPPING/inheritance."""

from __future__ import annotations

import collections
import datetime as dt
import json

import simplejson

import harness
import values as V

C = None  # placeholder so linters don't complain


def _user_schema(m, **field_kw):
    class UserSchema(m.Schema):
        name = m.fields.String(required=True)
        age = m.fields.Integer(validate=m.validate.Range(min=0))
        email = m.fields.Email(data_key="emailAddress")
        created = m.fields.DateTime(dump_only=True)
        password = m.fields.String(load_only=True)
        nick = m.fields.String(attribute="profile.nick")
        tags = m.fields.List(m.fields.String())

    return UserSchema


def _user_obj():
    return V.Obj(
        name="Monty",
        age=42,
        email="monty@python.org",
        created=V.DT_UTC,
        password="secret",
        profile=V.Obj(nick="mp"),
        tags=["a", "b"],
    )


def sc_basic_dump_load(m):
    S = _user_schema(m)
    s = S()
    good = {"name": "x", "age": 3, "emailAddress": "a@b.co", "password": "p", "nick": "n", "tags": ["t"]}
    return [
        s.dump(_user_obj()),
        s.load(good),
        m.capture(s.load, {"age": -1, "emailAddress": "bad", "created": "x", "tags": [1, None]}),
        s.validate(good),
        s.validate({"name": 1}),
        s.dumps(_user_obj()),
        m.capture(s.loads, json.dumps(good)),
        m.capture(s.loads, "{not json"),
        repr(s),
        sorted(s.fields),
        list(s.load_fields),
        list(s.dump_fields),
        list(s.declared_fields),
    ]


def sc_required_allow_none_defaults(m):
    class S(m.Schema):
        req = m.fields.Int(required=True)
        req_none = m.fields.Int(required=True, allow_none=True)
        opt = m.fields.Int()
        ld = m.fields.Int(load_default=5)
        ld_none = m.fields.Int(load_default=None)
        ld_call = m.fields.List(m.fields.Int(), load_default=list)
        dd = m.fields.Int(dump_default=7)
        dd_call = m.fields.Int(dump_default=lambda: 8)
        dd_none = m.fields.Int(dump_default=None)
        an = m.fields.Str(allow_none=True)

    s = S()
    a = s.load({"req": 1, "req_none": None})
    b = s.load({"req": 1, "req_none": 2})
    a["ld_call"].append(1)
    return [
        a,
        b,  # load_default callable produces a fresh list each time
        m.capture(s.load, {}),
        m.capture(s.load, {"req": None, "req_none": None, "opt": None, "ld": None, "ld_none": None, "an": None}),
        s.dump({}),
        s.dump({"dd": None, "dd_none": 1}),
        s.dump(V.Obj()),
        s.load({"req": 1, "req_none": 1}, partial=True),
        m.capture(s.load, {"req_none": None}, partial=("req",)),
    ]


def sc_data_key_attribute(m):
    class S(m.Schema):
        a = m.fields.Int(data_key="A")
        b = m.fields.Int(attribute="bb")
        c = m.fields.Int(attribute="x.y.z", data_key="C")
        d = m.fields.Str(data_key="")
        e = m.fields.Str(data_key="with.dot")

    s = S()
    return [
        s.dump({"a": 1, "bb": 2, "x": {"y": {"z": 3}}, "": "no", "d": "dee", "e": "ee"}),
        s.dump(V.Obj(a=1, bb=2, x=V.Obj(y={"z": 3}), d="dee", e="ee")),
        s.load({"A": 1, "b": 2, "C": 3, "": "empty", "with.dot": "dot"}),
        m.capture(s.load, {"a": 1, "A": "x", "bb": 2, "C": "q"}),
        m.capture(s.load, {"A": 1}, unknown=m.INCLUDE),
        s.dump({"x": {"y": None}}),
        s.dump({"x": None}),
        m.capture(s.dump, {"x": 5}),
    ]


def sc_data_key_collisions(m):
    def build1():
        class S(m.Schema):
            a = m.fields.Int(data_key="b")
            b = m.fields.Int()

        return S()

    def build2():
        class S(m.Schema):
            a = m.fields.Int(attribute="b")
            b = m.fields.Int()

        return S()

    def build3():
        class S(m.Schema):
            a = m.fields.Int(attribute="b", dump_only=True)
            b = m.fields.Int(data_key="a", load_only=True)

        return S().dump({"b": 1}), S().load({"a": 2})

    return [m.capture(build1), m.capture(build2), m.capture(build3)]


def _nested_schemas(m):
    class C(m.Schema):
        x = m.fields.Int()
        y = m.fields.Int()
        z = m.fields.Int()

    class B(m.Schema):
        c = m.fields.Nested(C)
        cs = m.fields.List(m.fields.Nested(C))
        p = m.fields.Int()
        q = m.fields.Int()

    class A(m.Schema):
        b = m.fields.Nested(B)
        bs = m.fields.Nested(B, many=True)
        d = m.fields.Dict(values=m.fields.Nested(C))
        t = m.fields.Int()
        u = m.fields.Int()

    return A, B, C


def _nested_data():
    c = {"x": 1, "y": 2, "z": 3}
    b = {"c": c, "cs": [c, c], "p": 4, "q": 5}
    return {"b": b, "bs": [b], "d": {"k": c}, "t": 6, "u": 7}


def sc_only_exclude(m):
    A, B, C = _nested_schemas(m)
    data = _nested_data()
    cases = [
        dict(only=("t",)),
        dict(only=["t", "b"]),
        dict(only=("b.p", "b.c.x", "t")),
        dict(only=("b.cs.y", "bs.q", "d.x")),
        dict(exclude=("t",)),
        dict(exclude=("b.c", "bs.cs.z", "d.y")),
        dict(only=("b", "t"), exclude=("b.p", "t")),
        dict(only=("b.c.x", "b.c.y"), exclude=("b.c.y",)),
        dict(only=()),
        dict(only=set(["t", "u"])),
        dict(exclude={"u"}),
        dict(only=("nope",)),
        dict(exclude=("nope",)),
        dict(only=("b.nope",)),
        dict(only="t"),
        dict(exclude="t"),
    ]
    res = []
    for kw in cases:
        def run(kw=kw):
            s = A(**kw)
            return (
                list(s.fields),
                s.only if s.only is None else sorted(s.only),
                sorted(s.exclude),
                s.dump(data),
                m.capture(s.load, data),
            )

        res.append((repr(kw), m.capture(run)))
    return res


def sc_only_exclude_meta(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()
        c = m.fields.Int()

        class Meta:
            exclude = ("c",)

    class T(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

        class Meta:
            fields = ("b", "a", "extra")

    class U(m.Schema):
        class Meta:
            fields = ("x", "y")

    def bad_fields():
        class X(m.Schema):
            class Meta:
                fields = "abc"

    def bad_exclude():
        class X(m.Schema):
            class Meta:
                exclude = "abc"

    return [
        S().dump({"a": 1, "b": 2, "c": 3}),
        S(exclude=("a",)).dump({"a": 1, "b": 2, "c": 3}),
        m.capture(S, only=("c",)),
        m.capture(lambda: T().dump({"a": 1, "b": 2, "extra": 3})),
        m.capture(lambda: U().dump({"x": 1, "y": 2})),
        m.capture(lambda: T(only=("a",)).dump({"a": 1, "b": 2})),
        m.capture(bad_fields),
        m.capture(bad_exclude),
    ]


def sc_load_only_dump_only(m):
    class C(m.Schema):
        x = m.fields.Int()
        y = m.fields.Int()

    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()
        c = m.fields.Nested(C)

        class Meta:
            load_only = ("a",)
            dump_only = ("b",)

    data = {"a": 1, "b": 2, "c": {"x": 3, "y": 4}}
    return [
        S().dump(data),
        m.capture(S().load, data),
        S(load_only=("b",)).dump(data),
        m.capture(S(dump_only=("a",)).load, data),
        S(load_only=("c.x",)).dump(data),
        m.capture(S(dump_only=("c.y",)).load, data),
        m.capture(S(dump_only=("c.y",), unknown=m.EXCLUDE).load, data),
        S(load_only=("c.x",), dump_only=("c.y",)).dump(data),
        m.capture(S(dump_only=("a", "b", "c")).load, data),
        m.capture(S(dump_only=("a", "b", "c"), unknown=m.INCLUDE).load, data),
        sorted(S(load_only=["a"], dump_only=["b"]).load_only),
        sorted(S().dump_only),
    ]


def sc_partial(m):
    class C(m.Schema):
        x = m.fields.Int(required=True)
        y = m.fields.Int(required=True)

    class S(m.Schema):
        a = m.fields.Int(required=True)
        b = m.fields.Int(required=True, data_key="B")
        c = m.fields.Nested(C, required=True)
        cs = m.fields.List(m.fields.Nested(C))
        d = m.fields.Dict(values=m.fields.Nested(C))

    payloads = [{}, {"c": {}}, {"c": {"x": 1}, "cs": [{}, {"y": 1}], "d": {"k": {}}}, {"a": 1, "B": 2}]
    partials = [None, True, False, (), ("a",), ["b"], {"c"}, ("c.x",), ("c.x", "c.y", "a"), ("cs.x",),
                ("d.x", "d.y"), ("B",), ("c.z",)]
    res = []
    for p in partials:
        for d in payloads:
            res.append((repr(p), m.capture(S().load, d, partial=p)))
            res.append((repr(p), "inst", m.capture(S(partial=p).load, d)))
            res.append((repr(p), "validate", m.capture(S().validate, d, partial=p)))
    return res


def sc_unknown(m):
    class C(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        a = m.fields.Int()
        c = m.fields.Nested(C)
        ce = m.fields.Nested(C, unknown=m.EXCLUDE)
        ci = m.fields.Nested(C, unknown=m.INCLUDE)
        cr = m.fields.Nested(C, unknown=m.RAISE)

    class SM(S):
        class Meta:
            unknown = m.INCLUDE

    class SE(S):
        class Meta:
            unknown = m.EXCLUDE

    sub = {"x": 1, "extra": 2}
    data = {"a": 1, "zz": 9, "c": sub, "ce": sub, "ci": sub, "cr": sub, 5: "intkey"}
    res = []
    for cls in (S, SM, SE):
        for inst in (None, m.EXCLUDE, m.INCLUDE, m.RAISE):
            for arg in (None, m.EXCLUDE, m.INCLUDE, m.RAISE):
                kw = {} if inst is None else {"unknown": inst}
                res.append((cls.__name__, inst, arg, m.capture(cls(**kw).load, dict(data), unknown=arg)))
    res.append(m.capture(S().load, data, unknown="bogus"))
    res.append(m.capture(S(unknown="bogus").load, data))
    return res


def sc_many(m):
    class S(m.Schema):
        a = m.fields.Int()

    class SM(m.Schema):
        a = m.fields.Int()

        class Meta:
            many = True

    items = [{"a": 1}, {"a": "x"}, {"a": 3}]
    res = []
    for cls in (S, SM):
        for inst in (None, True, False):
            for arg in (None, True, False, 0, 1, "", "yes"):
                kw = {} if inst is None else {"many": inst}
                s = cls(**kw)
                res.append((cls.__name__, inst, arg, m.capture(s.load, items, many=arg)))
                res.append((cls.__name__, inst, arg, m.capture(s.dump, items, many=arg)))
                res.append((cls.__name__, inst, arg, m.capture(s.validate, items, many=arg)))
    s = S(many=True)
    res += [
        m.capture(s.load, {"a": 1}),
        m.capture(s.load, "abc"),
        m.capture(s.load, None),
        m.capture(s.load, (x for x in [{"a": 1}])),
        m.capture(s.load, ({"a": 1},)),
        m.capture(s.dump, None),
        m.capture(s.dump, ({"a": i} for i in range(3))),
        m.capture(s.dump, {"a": 1}),
        m.capture(s.dump, "ab"),
        m.capture(S().load, [{"a": 1}]),
        m.capture(S().dump, None),
        repr(s),
    ]
    return res


def sc_index_errors(m):
    class C(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        a = m.fields.Int()
        cs = m.fields.Nested(C, many=True)
        lst = m.fields.List(m.fields.Int())

        class Meta:
            index_errors = False

    class S2(S):
        class Meta:
            index_errors = True

    data = [{"a": "x", "cs": [{"x": "y"}, {"x": 1}], "lst": [1, "z"]}, {"a": 1}, {"a": "q", "bad": 1}]
    return [
        m.capture(S(many=True).load, data),
        m.capture(S2(many=True).load, data),
        m.capture(S(many=True).load, [1, "x"]),
        m.capture(S2(many=True).load, [1, "x"]),
        m.capture(S().validate, data, many=True),
    ]


def sc_meta_formats(m):
    class S(m.Schema):
        dt_ = m.fields.DateTime(data_key="dt")
        d = m.fields.Date()
        t = m.fields.Time()
        dt_own = m.fields.DateTime(format="iso")
        l_dt = m.fields.List(m.fields.DateTime())
        tup = m.fields.Tuple((m.fields.Date(), m.fields.Time()))
        dd = m.fields.Dict(keys=m.fields.Date(), values=m.fields.DateTime())

        class Meta:
            datetimeformat = "%Y/%m/%d %H-%M"
            dateformat = "%d.%m.%Y"
            timeformat = "%H|%M"

    class R(m.Schema):
        dt_ = m.fields.DateTime(data_key="dt")

        class Meta:
            datetimeformat = "rfc"

    class TS(m.Schema):
        dt_ = m.fields.DateTime(data_key="dt")
        n = m.fields.NaiveDateTime()
        a = m.fields.AwareDateTime(default_timezone=dt.UTC)

        class Meta:
            datetimeformat = "timestamp"

    obj = {
        "dt_": V.DT_NAIVE,
        "d": V.D,
        "t": V.T,
        "dt_own": V.DT_UTC,
        "l_dt": [V.DT_UTC],
        "tup": (V.D, V.T),
        "dd": {V.D: V.DT_NAIVE},
    }
    s = S()
    dumped = s.dump(obj)
    return [
        dumped,
        m.capture(s.load, dumped),
        m.capture(s.load, {"dt": "2020-01-01T00:00:00"}),
        R().dump({"dt_": V.DT_UTC}),
        R().dump({"dt_": V.DT_NAIVE}),
        m.capture(R().load, {"dt": "Wed, 01 Jan 2020 10:00:00 +0000"}),
        TS().dump({"dt_": V.DT_UTC, "n": V.DT_NAIVE, "a": V.DT_CHI}),
        m.capture(TS().load, {"dt": 1.5e9, "n": "1600000000", "a": -1}),
        m.capture(TS().load, {"dt": True}),
        [s.fields[k].format for k in ("dt_", "d", "t", "dt_own")],
    ]


class _RenderMod:
    @staticmethod
    def dumps(obj, *args, **kwargs):
        return ("DUMPS", repr(obj), args, sorted(kwargs.items()))

    @staticmethod
    def loads(s, *args, **kwargs):
        return {"a": len(s), "kw": sorted(kwargs)}


def sc_render_module(m):
    class S(m.Schema):
        a = m.fields.Int()
        kw = m.fields.Raw()

        class Meta:
            render_module = _RenderMod

    class J(m.Schema):
        a = m.fields.Decimal()

        class Meta:
            render_module = simplejson

    import decimal

    return [
        S().dumps({"a": 1}, 1, 2, indent=3),
        S().loads("hello", extra=1, unknown=m.EXCLUDE),
        J().dumps({"a": decimal.Decimal("1.50")}),
        J().loads('{"a": 1.10}'),
        m.capture(m.Schema.from_dict({"a": m.fields.Raw()})().dumps, {"a": {1, 2}}),
        m.Schema.from_dict({"a": m.fields.Raw()})().dumps({"a": [1]}, sort_keys=True, indent=1),
        m.capture(m.Schema.from_dict({"a": m.fields.Int()})().loads, b'{"a": "1"}'),
        m.capture(m.Schema.from_dict({"a": m.fields.Int()})().loads, bytearray(b'[{"a": 1}]'), many=True),
        m.capture(m.Schema.from_dict({"a": m.fields.Int()})().loads, '{"a": 1, "b": 2}', unknown=m.INCLUDE,
                  partial=True),
    ]


def sc_meta_include_register_inheritance(m):
    class Base(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

        class Meta:
            include = {"class": m.fields.Str(), "from": m.fields.Int(data_key="FROM")}

    class Child(Base):
        b = m.fields.Str()  # override
        c = m.fields.Int()

    class Mixin:
        mx = m.fields.Int()

    class WithMixin(m.Schema, Mixin):
        own = m.fields.Int()

    class NoReg(m.Schema):
        x = m.fields.Int()

        class Meta:
            register = False

    def field_class_not_instance():
        class Bad(m.Schema):
            a = m.fields.Int

    return [
        list(Base._declared_fields),
        list(Child._declared_fields),
        list(WithMixin._declared_fields),
        Child().dump({"a": 1, "b": 2, "c": 3, "class": "k", "from": 4}),
        m.capture(Child().load, {"a": 1, "b": 2, "c": 3, "class": "k", "FROM": 4}),
        WithMixin().dump({"mx": 1, "own": 2}),
        m.capture(m.class_registry.get_class, "NoReg"),
        m.capture(field_class_not_instance),
        {k: (len(v), [x for x, _, _ in v]) for k, v in sorted(Child._hooks.items())},
        type(Base.opts).__name__,
        Base.opts.include is not None,
    ]


def sc_custom_opts_class(m):
    class MyOpts(m.SchemaOpts):
        def __init__(self, meta, *args, **kwargs):
            super().__init__(meta, *args, **kwargs)
            self.envelope = getattr(meta, "envelope", None)

    class Base(m.Schema):
        OPTIONS_CLASS = MyOpts

        @m.post_dump(pass_collection=True)
        def wrap(self, data, many, **kwargs):
            return {self.opts.envelope: data}

    class S(Base):
        a = m.fields.Int()

        class Meta:
            envelope = "item"

    return [S().dump({"a": 1}), S(many=True).dump([{"a": 1}]), S.opts.envelope]


def sc_from_dict(m):
    S = m.Schema.from_dict({"a": m.fields.Int(), "b": m.fields.Str(data_key="B")}, name="Gen")

    class Base(m.Schema):
        z = m.fields.Int()

        class Meta:
            unknown = m.INCLUDE

    S2 = Base.from_dict({"a": m.fields.Int()})
    return [
        S.__name__,
        S().dump({"a": 1, "b": "x"}),
        S().load({"a": "2", "B": "y"}),
        m.capture(m.class_registry.get_class, "Gen"),
        S2().load({"a": 1, "z": 2, "q": 3}),
        list(S2._declared_fields),
        repr(S2()),
        S.opts.register,
    ]


def sc_class_registry(m):
    class RegTarget1(m.Schema):
        v = m.fields.Int()

    class Holder(m.Schema):
        by_name = m.fields.Nested("RegTarget1")
        by_path = m.fields.Nested(f"{__name__}.RegTarget1")
        missing_ = m.fields.Nested("DoesNotExist")

    h = Holder()
    return [
        h.dump({"by_name": {"v": 1}, "by_path": {"v": 2}}) if False else m.capture(
            Holder(exclude=("missing_",)).dump, {"by_name": {"v": 1}, "by_path": {"v": 2}}
        ),
        m.capture(h.dump, {"missing_": {"v": 1}}),
        m.capture(h.load, {"missing_": {"v": 1}}),
        m.capture(m.class_registry.get_class, "RegTarget1"),
        m.capture(m.class_registry.get_class, "RegTarget1", all=True),
        m.capture(m.class_registry.get_class, "nope"),
    ]


def sc_class_registry_duplicates(m):
    def make(modname):
        cls = type("DupRegName", (m.Schema,), {"__module__": modname, "v": m.fields.Int()})
        return cls

    a = make("mod_a")
    b = make("mod_b")
    out = [
        m.capture(m.class_registry.get_class, "DupRegName"),
        m.capture(lambda: [c.__module__ for c in m.class_registry.get_class("DupRegName", all=True)]),
        m.capture(m.class_registry.get_class, "mod_a.DupRegName"),
        m.capture(m.fields.Nested("DupRegName").__getattribute__, "schema"),
    ]
    # cleanup
    for k in ("DupRegName", "mod_a.DupRegName", "mod_b.DupRegName"):
        m.class_registry._registry.pop(k, None)
    return out, a.__name__, b.__name__


def sc_dict_class(m):
    class S(m.Schema):
        dict_class = collections.OrderedDict
        b = m.fields.Int()
        a = m.fields.Int(attribute="x.y")
        n = m.fields.Nested(lambda: N())

    class N(m.Schema):
        z = m.fields.Int()

    s = S()
    return [
        s.dump({"b": 1, "x": {"y": 2}, "n": {"z": 3}}),
        s.load({"b": 1, "a": 2, "n": {"z": 3}}),
        m.capture(s.load, {"b": "x", "n": {"z": "q"}}),
        S(many=True).dump([{"b": 1}]),
        type(s.fields).__name__,
        type(s.load_fields).__name__,
        type(s.dump_fields).__name__,
    ]


def sc_handle_error(m):
    class S(m.Schema):
        a = m.fields.Int()

        def handle_error(self, error, data, *, many, **kwargs):
            m.rec("handle_error", error.messages, data, many, sorted(kwargs.items()))

    class S2(m.Schema):
        a = m.fields.Int()

        def handle_error(self, error, data, *, many, **kwargs):
            raise ValueError(("custom", error.messages, many, kwargs.get("partial")))

    return [
        m.capture(S().load, {"a": "x"}),
        m.capture(S().load, [{"a": "x"}], many=True, partial=True),
        m.capture(S().validate, {"a": "x"}),
        m.capture(S2().load, {"a": "x"}),
        m.capture(S2().validate, {"a": "x"}),
        S().load({"a": 1}),
    ]


def sc_get_attribute(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str(attribute="bb")
        n = m.fields.Nested(lambda: N())

        def get_attribute(self, obj, attr, default):
            m.rec("get_attribute", attr, type(default).__name__)
            if attr == "a":
                return 99
            return super().get_attribute(obj, attr, default)

    class N(m.Schema):
        z = m.fields.Int()

        def get_attribute(self, obj, attr, default):
            m.rec("N.get_attribute", attr)
            return obj.get("zz", default)

    return [S().dump({"bb": "x", "n": {"zz": 5}}), S(many=True).dump([{"a": 1}, {}])]


def sc_on_bind_field(m):
    class S(m.Schema):
        first_name = m.fields.Str()
        last_name = m.fields.Str()

        def on_bind_field(self, field_name, field_obj):
            m.rec("bind", field_name, type(field_obj).__name__)
            field_obj.data_key = field_name.upper()

    return [S().dump({"first_name": "a", "last_name": "b"}), S().load({"FIRST_NAME": "x"})]


def sc_schema_error_messages(m):
    class S(m.Schema):
        error_messages = {"unknown": "Nope: unknown", "type": "Wrong type!"}
        a = m.fields.Int()

    class T(S):
        error_messages = {"unknown": "T unknown"}

    return [
        m.capture(S().load, {"b": 1}),
        m.capture(S().load, [1]),
        m.capture(T().load, {"b": 1}),
        m.capture(T().load, "str"),
        T().error_messages,
        m.capture(S(many=True).load, {"a": 1}),
    ]


def sc_schema_ctor_errors(m):
    class S(m.Schema):
        a = m.fields.Int()

    return [
        m.capture(S, only="a"),
        m.capture(S, exclude="a"),
        m.capture(S, only=("a", "b")),
        m.capture(S, exclude=["zzz"]),
        m.capture(S, only=[]),
        m.capture(S, load_only="a"),  # a string is iterable -> set("a")
        m.capture(lambda: sorted(S(load_only="a").load_only)),
        m.capture(S, 1),
        m.capture(lambda: S(only=(x for x in ["a"])).dump({"a": 1})),
    ]


def sc_type_mapping_and_misc(m):
    return [
        sorted((k.__name__, v.__name__) for k, v in m.Schema.TYPE_MAPPING.items()),
        m.Schema.set_class.__name__,
        m.Schema.dict_class.__name__,
        m.Schema._default_error_messages,
        m.schema.BaseSchema is m.Schema,
        repr(m.missing),
        bool(m.missing),
        len(m.missing),
        (m.EXCLUDE, m.INCLUDE, m.RAISE),
        sorted(m.pkg.__all__),
        sorted(m.fields.__all__),
        __import__("copy").copy(m.missing) is m.missing,
        __import__("copy").deepcopy({"a": m.missing})["a"] is m.missing,
    ]


def sc_dump_object_kinds(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str(attribute="b.c")

    import types as _t

    return [
        m.capture(S().dump, V.Obj(a=1, b=V.Obj(c="x"))),
        m.capture(S().dump, {"a": 1, "b": {"c": "x"}}),
        m.capture(S().dump, collections.OrderedDict(a=1)),
        m.capture(S().dump, V.MyMapping({"a": 1})),
        m.capture(S().dump, _t.MappingProxyType({"a": 1})),
        m.capture(S().dump, V.KeyErrorGetitem()),
        m.capture(S().dump, V.RaisingGetitem()),
        m.capture(S().dump, V.RaisingGetattr()),
        m.capture(S().dump, [1, 2]),
        m.capture(S().dump, "string"),
        m.capture(S().dump, None),
        m.capture(S().dump, 5),
        m.capture(S().dump, collections.namedtuple("NT", "a b")(1, {"c": "q"})),
        m.capture(S().dump, collections.defaultdict(lambda: 7)),
    ]




def sc_unknown_many_keys_order(m):
    """Many unknown keys: order is hash-dependent in the reference (set iteration);
    compared with the documented unknown-key relaxation."""

    class C(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        a = m.fields.Int()
        z = m.fields.Int(data_key="Z")
        c = m.fields.Nested(C)

        @m.validates_schema(skip_on_field_errors=False)
        def v(self, data, **kw):
            raise m.ValidationError("after unknown")

    data = {f"unk{i}": i for i in range(12)}
    data.update({"a": "x", "Z": 1, "c": {"x": 1, "q1": 1, "q2": 2, "q3": 3}})
    data.update({f"late{i}": i for i in range(5)})
    return [
        m.capture(S().load, dict(data)),
        m.capture(S(many=True).load, [dict(data), dict(data)]),
        m.capture(S(unknown=m.INCLUDE).load, {k: v for k, v in data.items() if k != "a"}),
        m.capture(S(unknown=m.INCLUDE, many=True).load, [{k: v for k, v in data.items() if k != "a"}]),
    ]


test_scenario = harness.collect(globals())
