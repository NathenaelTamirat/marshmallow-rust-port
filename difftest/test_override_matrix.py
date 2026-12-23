"""Extension-point matrix: for every method defined on every built-in field class and on
Schema, a subclass overrides exactly that one method with a logging wrapper that calls
super(). dump / load / validate (single + many, valid + invalid) are compared, including the
log of which overridden methods were called, in which order, with which arguments.

A native engine that decides "is this the original method?" must notice every override and
must call overridden methods exactly when (and as often as) the original does.
"""

from __future__ import annotations

import inspect

import pytest

import harness

_FIELD_SAMPLES = {
    # field factory name -> (constructor kwargs, valid input, invalid input, dump value)
    "Raw": ({}, 1, None, 1),
    "String": ({}, "s", 1, "s"),
    "Integer": ({}, "1", "x", 1),
    "Float": ({}, "1.5", "x", 1.5),
    "Decimal": ({}, "1.5", "x", None),
    "Boolean": ({}, "true", "maybe", True),
    "DateTime": ({}, "2020-01-02T03:04:05", "x", None),
    "Date": ({}, "2020-01-02", "x", None),
    "Time": ({}, "03:04:05", "x", None),
    "TimeDelta": ({}, 5, "x", None),
    "UUID": ({}, "12345678-1234-5678-1234-567812345678", "x", None),
    "Email": ({}, "a@b.com", "nope", "a@b.com"),
    "Url": ({}, "http://x.com", "nope", "http://x.com"),
    "IP": ({}, "1.2.3.4", "x", None),
    "List": ({"args": "Int"}, ["1", "2"], ["x"], [1, 2]),
    "Tuple": ({"args": "IntTuple"}, ["1"], ["x"], (1,)),
    "Dict": ({"keys": "Str", "values": "Int"}, {"a": "1"}, {"a": "x"}, {"a": 1}),
    "Nested": ({"args": "Inner"}, {"x": "1"}, {"x": "y"}, {"x": 1}),
    "Pluck": ({"args": "InnerX"}, "1", "y", {"x": 1}),
    "Enum": ({"args": "Color"}, "RED", "PURPLE", None),
    "Constant": ({"args": "Const"}, "anything", None, "anything"),
}


def _field_methods(m, name):
    cls = getattr(m.fields, name)
    names = set()
    for klass in cls.__mro__:
        if klass.__module__.endswith(".fields"):
            for attr, val in vars(klass).items():
                if callable(val) and not isinstance(val, (staticmethod, classmethod, type)) and attr not in (
                    "__init__", "__repr__", "__deepcopy__", "__init_subclass__", "__class_getitem__"):
                    names.add(attr)
    return sorted(names)


def _build_field(m, name, overrides):
    import datetime as dt
    import enum

    cls = getattr(m.fields, name)
    ns = {}
    for meth in overrides:
        orig = getattr(cls, meth)

        def make(meth=meth, orig=orig):
            def wrapper(self, *a, **kw):
                m.rec("call", name, meth, len(a), sorted(kw))
                return orig(self, *a, **kw)

            return wrapper

        ns[meth] = make()
    sub = type(f"Sub{name}", (cls,), ns)
    kwargs, *_ = _FIELD_SAMPLES[name]
    args = []
    special = kwargs.get("args")
    kw = {k: v for k, v in kwargs.items() if k != "args"}
    if "keys" in kw:
        kw = {"keys": m.fields.Str(), "values": m.fields.Int()}
    if special == "Int":
        args = [m.fields.Int()]
    elif special == "IntTuple":
        args = [(m.fields.Int(),)]
    elif special in ("Inner", "InnerX"):
        class Inner(m.Schema):
            x = m.fields.Int()

        args = [Inner] + (["x"] if special == "InnerX" else [])
    elif special == "Color":
        class Color(enum.Enum):
            RED = 1
            BLUE = 2

        args = [Color]
    elif special == "Const":
        args = ["anything"]
    _ = dt
    return sub(*args, **kw)


def _exercise(m, name, overrides):
    _, valid, invalid, dump_val = _FIELD_SAMPLES[name]
    f = _build_field(m, name, overrides)

    class S(m.Schema):
        v = f

    out = []
    for inp in (valid, invalid):
        out.append(m.capture(S().load, {"v": inp}))
        out.append(m.capture(S(many=True).load, [{"v": inp}, {}]))
        out.append(m.capture(S().validate, {"v": inp}))
    out.append(m.capture(S().load, {}))
    if dump_val is not None:
        out.append(m.capture(S().dump, {"v": dump_val}))
        out.append(m.capture(S(many=True).dump, [{"v": dump_val}, {}]))
    out.append(m.capture(S().dump, {}))
    return out


def _cases():
    import marshmallow  # port; method names are identical in both (checked by test_api_surface)

    class _M:
        fields = marshmallow.fields

    cases = []
    for name in _FIELD_SAMPLES:
        for meth in _field_methods(_M, name):
            cases.append((name, meth))
    return cases


@pytest.mark.parametrize(("field", "method"), _cases())
def test_field_override(field, method):
    def sc(m):
        return _exercise(m, field, [method])

    sc.__name__ = f"override_{field}_{method}"
    harness.assert_same(sc)


_SCHEMA_METHODS = [
    "get_attribute", "handle_error", "on_bind_field", "_serialize", "_deserialize", "_do_load",
    "_invoke_dump_processors", "_invoke_load_processors", "_invoke_field_validators",
    "_invoke_schema_validators", "_invoke_processors", "_run_validator", "_call_and_store",
    "_bind_field", "_init_fields", "_normalize_nested_options",
    "dump", "load", "validate", "dumps", "loads",
]


@pytest.mark.parametrize("method", _SCHEMA_METHODS)
def test_schema_override(method):
    def sc(m):
        orig = getattr(m.Schema, method)
        if isinstance(inspect.getattr_static(m.Schema, method), (staticmethod, classmethod)):
            return "static/classmethod"

        def wrapper(self, *a, **kw):
            m.rec("call", method, len(a), sorted(kw))
            return orig(self, *a, **kw)

        class Inner(m.Schema):
            x = m.fields.Int()

        class S(m.Schema):
            a = m.fields.Int()
            n = m.fields.Nested(Inner)
            l = m.fields.List(m.fields.Nested(Inner))

            @m.pre_load
            def pl(self, data, **kw):
                return data

            @m.post_dump
            def pd(self, data, **kw):
                return data

            @m.validates("a")
            def va(self, value, **kw):
                if value == 13:
                    raise m.ValidationError("thirteen")

            @m.validates_schema
            def vs(self, data, **kw):
                pass

        setattr(S, method, wrapper)
        s = S()
        out = []
        for inp in ({"a": 1, "n": {"x": 1}, "l": [{"x": 2}]}, {"a": 13, "n": {"x": "y"}, "l": "nope"}):
            out.append(m.capture(s.load, inp))
            out.append(m.capture(s.validate, inp))
            out.append(m.capture(S(many=True).load, [inp]))
        out.append(m.capture(s.dump, {"a": 1, "n": {"x": 1}, "l": [{"x": 2}]}))
        out.append(m.capture(S(many=True).dump, [{"a": 1}]))
        if method in ("dumps", "loads"):
            out.append(m.capture(s.dumps, {"a": 1}))
            out.append(m.capture(s.loads, '{"a": 1}'))
        return out

    sc.__name__ = f"schema_override_{method}"
    harness.assert_same(sc)
