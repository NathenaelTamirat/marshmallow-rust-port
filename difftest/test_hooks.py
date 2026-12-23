"""Decorators: pre/post load/dump (pass_collection, pass_original), validates
(multiple fields, data_key, attribute, many), validates_schema (pass_collection,
pass_original, skip_on_field_errors), ordering, errors raised from hooks, inheritance
and overriding of hooks, kwargs received by hooks."""

from __future__ import annotations

import harness
import values as V


def _logging_schema(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str(data_key="B")

        @m.pre_load
        def pl(self, data, **kw):
            m.rec("pre_load", data, sorted(kw.items()))
            if isinstance(data, dict):
                data = dict(data)
                data.setdefault("a", 0)
            return data

        @m.pre_load(pass_collection=True)
        def plc(self, data, many, **kw):
            m.rec("pre_load_coll", many, sorted(kw.items()))
            return data

        @m.post_load
        def pol(self, data, **kw):
            m.rec("post_load", data, sorted(kw.items()))
            data["post"] = True
            return data

        @m.post_load(pass_collection=True, pass_original=True)
        def polc(self, data, original, many, **kw):
            m.rec("post_load_coll", many, original, sorted(kw.items()))
            return data

        @m.post_load(pass_original=True)
        def polo(self, data, original, **kw):
            m.rec("post_load_orig", original)
            return data

        @m.pre_dump
        def pd(self, obj, **kw):
            m.rec("pre_dump", obj, sorted(kw.items()))
            return obj

        @m.pre_dump(pass_collection=True)
        def pdc(self, obj, many, **kw):
            m.rec("pre_dump_coll", many)
            return obj

        @m.post_dump
        def pod(self, data, **kw):
            m.rec("post_dump", data, sorted(kw.items()))
            data["dumped"] = 1
            return data

        @m.post_dump(pass_original=True)
        def podo(self, data, original, **kw):
            m.rec("post_dump_orig", original)
            return data

        @m.post_dump(pass_collection=True, pass_original=True)
        def podc(self, data, original, many, **kw):
            m.rec("post_dump_coll", many, original)
            return {"wrapped": data} if many else data

        @m.validates("a")
        def va(self, value, **kw):
            m.rec("validates_a", value, sorted(kw.items()))

        @m.validates_schema
        def vs(self, data, **kw):
            m.rec("validates_schema", data, sorted(kw.items()))

        @m.validates_schema(pass_collection=True, pass_original=True)
        def vsc(self, data, original, **kw):
            m.rec("validates_schema_coll", original, sorted(kw.items()))

    return S


def sc_hook_order_single(m):
    S = _logging_schema(m)
    s = S()
    return [
        s.load({"a": 1, "B": "x"}),
        s.load({"B": "x"}, partial=True, unknown=m.EXCLUDE),
        s.dump({"a": 1, "b": "y"}),
        s.validate({"a": 2}),
        m.log[:],
    ]


def sc_hook_order_many(m):
    S = _logging_schema(m)
    s = S(many=True)
    return [
        s.load([{"a": 1}, {"B": "q"}]),
        s.dump([{"a": 1}, {"b": "y"}]),
        s.validate([{"a": "bad"}, {"a": 2}]),
        m.capture(s.load, [{"a": "bad"}, {"a": 2}]),
        m.capture(s.load, {"not": "list"}),
    ]


def sc_hooks_raise_validation_error(m):
    class PreLoadErr(m.Schema):
        a = m.fields.Int()

        @m.pre_load
        def p(self, data, **kw):
            raise m.ValidationError("pre bad")

    class PreLoadErrField(m.Schema):
        a = m.fields.Int()

        @m.pre_load
        def p(self, data, **kw):
            raise m.ValidationError("pre bad", "a")

    class PreLoadErrDict(m.Schema):
        a = m.fields.Int()

        @m.pre_load(pass_collection=True)
        def p(self, data, many, **kw):
            raise m.ValidationError({"a": ["x"], "_schema": ["s"]})

    class PostLoadErr(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def p(self, data, **kw):
            raise m.ValidationError("post bad", field_name="a", extra=1)

    class PostLoadErrDict(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def p(self, data, **kw):
            raise m.ValidationError({"x": "y"}, field_name="q")

    class PostDumpErr(m.Schema):
        a = m.fields.Int()

        @m.post_dump
        def p(self, data, **kw):
            raise m.ValidationError("dump hooks may raise too")

    class PreDumpTypeErr(m.Schema):
        a = m.fields.Int()

        @m.pre_dump
        def p(self, data, **kw):
            raise TypeError("plain error")

    res = []
    for cls in (PreLoadErr, PreLoadErrField, PreLoadErrDict, PostLoadErr, PostLoadErrDict):
        res.append((cls.__name__, m.capture(cls().load, {"a": 1})))
        res.append((cls.__name__, "many", m.capture(cls(many=True).load, [{"a": 1}, {"a": "x"}])))
        res.append((cls.__name__, "validate", m.capture(cls().validate, {"a": 1})))
        res.append((cls.__name__, "badfield", m.capture(cls().load, {"a": "x"})))
    res.append(m.capture(PostDumpErr().dump, {"a": 1}))
    res.append(m.capture(PreDumpTypeErr().dump, {"a": 1}))
    return res


def sc_validates_variants(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int(data_key="B")
        c = m.fields.Int(attribute="cc")
        d = m.fields.Int(dump_only=True)
        e = m.fields.Int()

        @m.validates("a", "b", "c")
        def multi(self, value, data_key, **kw):
            m.rec("multi", value, data_key, sorted(kw))
            if value < 0:
                raise m.ValidationError(f"neg via {data_key}")

        @m.validates("d")
        def dump_only_field(self, value, **kw):
            m.rec("d", value)

        @m.validates("e")
        def e_dict(self, value, **kw):
            if value == 1:
                raise m.ValidationError({"sub": ["dict msg"]})
            if value == 2:
                raise m.ValidationError(["l1", "l2"])
            if value == 3:
                raise m.ValidationError("with kwargs", foo="bar")
            if value == 4:
                raise m.ValidationError("other field", field_name="a")
            if value == 5:
                raise KeyError("plain")
            return "ignored return"

    s = S()
    res = [
        s.load({"a": 1, "B": 2, "c": 3}),
        m.capture(s.load, {"a": -1, "B": -2, "c": -3}),
        m.capture(s.load, {"a": "x", "B": -2}),
        m.capture(S(many=True).load, [{"a": -1}, {"B": 1}, {"c": -5}]),
        m.capture(S(only=("a",)).load, {"a": -1}),
        m.capture(S(exclude=("c",)).load, {"c": -1, "a": -1}, unknown=m.INCLUDE),
    ]
    for e in range(6):
        res.append((e, m.capture(s.load, {"e": e})))
        res.append((e, "many", m.capture(S(many=True).load, [{"e": e}])))
    return res


def sc_validates_nonexistent_field(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.validates("nope")
        def v(self, value, **kw):
            pass

    return [m.capture(S().load, {"a": 1}), m.capture(S().validate, {"a": 1})]


def sc_validates_schema_variants(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int(data_key="B")
        c = m.fields.Int(attribute="cc")

        @m.validates_schema
        def always(self, data, **kw):
            m.rec("always", data, sorted(kw.items()))
            if data.get("a") == 1:
                raise m.ValidationError("schema-level")
            if data.get("a") == 2:
                raise m.ValidationError("on b", "b")
            if data.get("a") == 3:
                raise m.ValidationError({"a": ["d1"], "zz": "d2"})
            if data.get("a") == 4:
                raise m.ValidationError(["l1", "l2"], "c")
            if data.get("a") == 5:
                raise m.ValidationError("unknown field name", "not_a_field")
            if data.get("a") == 6:
                raise m.ValidationError("bad", field_name="_schema")

        @m.validates_schema(skip_on_field_errors=False)
        def noskip(self, data, **kw):
            m.rec("noskip", data)
            raise m.ValidationError("noskip ran")

        @m.validates_schema(pass_original=True)
        def orig(self, data, original_data, **kw):
            m.rec("orig", original_data)

        @m.validates_schema(pass_collection=True)
        def coll(self, data, many, **kw):
            m.rec("coll", many, type(data).__name__)

    s = S()
    res = []
    for a in range(7):
        res.append((a, m.capture(s.load, {"a": a, "B": 1, "c": 2})))
    res.append(m.capture(s.load, {"a": "x"}))
    res.append(m.capture(S(many=True).load, [{"a": 1}, {"a": 2}, {"a": "bad"}]))
    res.append(m.capture(S(many=True).load, [{"a": 0}, {"a": 0}]))
    res.append(m.capture(S().validate, {"a": 1}))
    return res


def sc_validates_schema_declared_but_excluded(m):
    class S(m.Schema):
        a = m.fields.Int(data_key="AA")
        b = m.fields.Int()

        @m.validates_schema
        def v(self, data, **kw):
            raise m.ValidationError("err on a", "a")

        @m.validates("a")
        def va(self, value, **kw):
            m.rec("va", value)

    return [m.capture(S(exclude=("a",)).load, {"b": 1}), m.capture(S(only=("b",)).load, {"b": 1})]


def sc_hook_inheritance_override(m):
    class Base(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def p1(self, data, **kw):
            m.rec("Base.p1")
            return data

        @m.post_load
        def p2(self, data, **kw):
            m.rec("Base.p2")
            return data

    class Child(Base):
        def p1(self, data, **kw):  # override WITHOUT decorator -> no longer a hook
            m.rec("Child.p1 (should not run)")
            return data

        @m.post_load
        def p3(self, data, **kw):
            m.rec("Child.p3")
            return data

    class Child2(Base):
        @m.post_load
        def p2(self, data, **kw):  # override with decorator
            m.rec("Child2.p2")
            return data

    return [
        Base().load({"a": 1}),
        Child().load({"a": 1}),
        Child2().load({"a": 1}),
        sorted((k, sorted(n for n, _, _ in v)) for k, v in Child._hooks.items()),
    ]


def sc_hook_multiple_tags_and_returns(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.pre_load
        @m.pre_dump
        def both(self, data, **kw):
            m.rec("both", sorted(kw))
            return data

        @m.post_load
        def returns_none(self, data, **kw):
            return None

        @m.post_dump
        def returns_list(self, data, **kw):
            return [data]

    class T(m.Schema):
        a = m.fields.Int()

        @m.pre_load
        def to_list(self, data, **kw):
            return [data]

    return [
        S().load({"a": 1}),
        S().dump({"a": 1}),
        S(many=True).load([{"a": 1}]),
        S(many=True).dump([{"a": 1}]),
        m.capture(T().load, {"a": 1}),
    ]


def sc_pre_load_changes_many_shape(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.pre_load(pass_collection=True)
        def unwrap(self, data, many, **kw):
            return data["items"] if many else data["item"]

        @m.post_dump(pass_collection=True)
        def wrap(self, data, many, **kw):
            return {"items" if many else "item": data}

        @m.post_load(pass_collection=True, pass_original=True)
        def orig(self, data, original, many, **kw):
            m.rec("orig", original)
            return data

    return [
        S().load({"item": {"a": 1}}),
        S(many=True).load({"items": [{"a": 1}, {"a": 2}]}),
        S().dump({"a": 3}),
        S(many=True).dump([{"a": 3}]),
        m.capture(S().load, {"a": 1}),
    ]


def sc_post_dump_pass_original_many_zip_longest(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.pre_dump(pass_collection=True)
        def drop_last(self, data, many, **kw):
            return list(data)[:-1] if many else data

        @m.post_dump(pass_original=True)
        def o(self, data, original, **kw):
            m.rec("orig", original)
            return data

        @m.post_load(pass_original=True)
        def lo(self, data, original, **kw):
            m.rec("lorig", original)
            return data

    class T(S):
        @m.pre_load(pass_collection=True)
        def add_item(self, data, many, **kw):
            return list(data) + [{"a": 9}] if many else data

    return [
        S(many=True).dump([{"a": 1}, {"a": 2}, {"a": 3}]),
        m.capture(T(many=True).load, [{"a": 1}]),
    ]


def sc_validates_schema_many_zip_strict(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.pre_load(pass_collection=True)
        def add(self, data, many, **kw):
            return list(data) + [{"a": 2}] if many else data

        @m.validates_schema(pass_original=True)
        def v(self, data, original, **kw):
            m.rec(data, original)

    return [m.capture(S(many=True).load, [{"a": 1}])]


def sc_hooks_with_nested(m):
    class Inner(m.Schema):
        x = m.fields.Int()

        @m.pre_load
        def ipl(self, data, **kw):
            m.rec("inner pre_load", data, sorted(kw.items()))
            return data

        @m.post_load
        def ipol(self, data, **kw):
            m.rec("inner post_load", data)
            return V.Obj(**data)

        @m.post_dump
        def ipd(self, data, **kw):
            m.rec("inner post_dump", data, sorted(kw.items()))
            return data

        @m.validates_schema
        def ivs(self, data, **kw):
            if getattr(data, "get", None) and data.get("x") == 0:
                raise m.ValidationError("zero")

    class Outer(m.Schema):
        i = m.fields.Nested(Inner)
        il = m.fields.Nested(Inner, many=True)
        li = m.fields.List(m.fields.Nested(Inner))

        @m.post_load
        def opl(self, data, **kw):
            m.rec("outer post_load", sorted(data))
            return data

    return [
        Outer().load({"i": {"x": 1}, "il": [{"x": 2}], "li": [{"x": 3}]}),
        m.capture(Outer().load, {"i": {"x": 0}, "il": [{"x": 0}, {"x": "q"}], "li": [{"x": 0}]}),
        Outer().dump({"i": {"x": 1}, "il": [{"x": 2}], "li": [{"x": 3}]}),
        m.capture(Outer().load, {"i": {"x": 1}}, partial=True),
    ]


def sc_decorator_misc(m):
    def plain(self, data, **kw):
        return data

    deco = m.post_load(plain)
    return [
        sorted(deco.__marshmallow_hook__),
        sorted((k, v) for k, v in [(t, [(mm, sorted(kw.items())) for mm, kw in cfg]) for t, cfg in
                                   deco.__marshmallow_hook__.items()]),
        m.decorators.PRE_DUMP, m.decorators.POST_DUMP, m.decorators.PRE_LOAD, m.decorators.POST_LOAD,
        m.decorators.VALIDATES, m.decorators.VALIDATES_SCHEMA,
        m.capture(lambda: m.validates("a")(plain).__marshmallow_hook__["validates"]),
        m.capture(lambda: m.validates_schema(plain).__marshmallow_hook__["validates_schema"]),
        m.capture(lambda: m.decorators.set_hook(None, "x")),
    ]




def sc_hook_alphabetical_order(m):
    """Hooks of one tag run in alphabetical method-name order (dir()), not definition order."""

    class S(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def zeta(self, data, **kw):
            m.rec("zeta")
            return data

        @m.post_load
        def alpha(self, data, **kw):
            m.rec("alpha")
            return data

        @m.post_load
        def Mid(self, data, **kw):  # uppercase sorts before lowercase
            m.rec("Mid")
            return data

        @m.post_load
        def _private(self, data, **kw):
            m.rec("_private")
            return data

        @m.validates_schema
        def vz(self, data, **kw):
            m.rec("vz")

        @m.validates_schema
        def va(self, data, **kw):
            m.rec("va")

        @m.pre_dump
        def pz(self, obj, **kw):
            m.rec("pz")
            return obj

        @m.pre_dump
        def pa(self, obj, **kw):
            m.rec("pa")
            return obj

        @m.post_dump(pass_collection=True)
        def c2(self, data, **kw):
            m.rec("c2")
            return data

        @m.post_dump(pass_collection=True)
        def c1(self, data, **kw):
            m.rec("c1")
            return data

        @m.validates("a")
        def v2(self, value, **kw):
            m.rec("v2")

        @m.validates("a")
        def v1(self, value, **kw):
            m.rec("v1")

    class Child(S):
        @m.post_load
        def beta(self, data, **kw):
            m.rec("beta")
            return data

    return [S().load({"a": 1}), S().dump({"a": 1}), Child().load({"a": 1}), S(many=True).load([{"a": 1}, {"a": 2}]),
            m.log[:]]


def sc_dump_none_many(m):
    class S(m.Schema):
        a = m.fields.Int(dump_default=1)

        @m.post_dump(pass_collection=True)
        def pc(self, data, many, **kw):
            m.rec("pc", many, data)
            return data

        @m.pre_dump
        def p(self, obj, many, **kw):
            m.rec("pre", many, obj)
            return obj

    return [m.capture(S(many=True).dump, None), m.capture(S().dump, None, many=True),
            m.capture(S(many=True).dump, []), m.capture(S(many=True).dump, [None])]


def sc_pre_load_changes_list_length(m):
    """zip(strict=True) in per-item schema validators vs zip_longest in post_load."""

    def make(delta):
        class S(m.Schema):
            a = m.fields.Int()

            @m.pre_load(pass_collection=True)
            def change(self, data, many, **kw):
                if not many:
                    return data
                return list(data)[:delta] if delta < 0 else list(data) + [{"a": 100 + i} for i in range(delta)]

            @m.post_load(pass_original=True)
            def po(self, data, original, **kw):
                m.rec("post_load orig", original)
                return data

        class SV(S):
            @m.validates_schema(pass_original=True)
            def v(self, data, original, **kw):
                m.rec("validator", data, original)

        class SVnoorig(S):
            @m.validates_schema
            def v(self, data, **kw):
                m.rec("validator-noorig", data)

        return S, SV, SVnoorig

    out = []
    for delta in (-1, 1, 2):
        for cls in make(delta):
            out.append((delta, cls.__name__, m.capture(cls(many=True).load, [{"a": 1}, {"a": 2}])))
            out.append((delta, cls.__name__, "validate", m.capture(cls(many=True).validate, [{"a": 1}, {"a": 2}])))
    return out


test_scenario = harness.collect(globals())
