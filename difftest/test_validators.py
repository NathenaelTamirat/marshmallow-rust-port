"""Every built-in validator: constructor args, messages (default and custom with all
format placeholders), __call__ on typical/adversarial inputs, repr, OneOf.options,
And composition, and their use inside fields (incl. error aggregation)."""

from __future__ import annotations

import re

import pytest

import harness
import values as V

VALIDATORS = [
    ("Range-min", lambda m: m.validate.Range(min=1)),
    ("Range-max", lambda m: m.validate.Range(max=10)),
    ("Range-both", lambda m: m.validate.Range(1, 10)),
    ("Range-exclusive", lambda m: m.validate.Range(1, 10, min_inclusive=False, max_inclusive=False)),
    ("Range-min-exclusive", lambda m: m.validate.Range(min=0, min_inclusive=False)),
    ("Range-max-exclusive", lambda m: m.validate.Range(max=0, max_inclusive=False)),
    ("Range-error", lambda m: m.validate.Range(1, 10, error="{input} not in [{min}, {max}]")),
    ("Range-none", lambda m: m.validate.Range()),
    ("Range-float", lambda m: m.validate.Range(0.5, 1.5)),
    ("Range-str", lambda m: m.validate.Range("b", "y")),
    ("Range-dates", lambda m: m.validate.Range(V.D, None)),
    ("Length-min", lambda m: m.validate.Length(min=2)),
    ("Length-max", lambda m: m.validate.Length(max=2)),
    ("Length-both", lambda m: m.validate.Length(1, 3)),
    ("Length-equal", lambda m: m.validate.Length(equal=3)),
    ("Length-error", lambda m: m.validate.Length(1, 2, error="len {input!r} {min} {max} {equal}")),
    ("Length-equal-error", lambda m: m.validate.Length(equal=0, error="E{equal}")),
    ("Equal", lambda m: m.validate.Equal(42)),
    ("Equal-str", lambda m: m.validate.Equal("abc", error="{input} != {other}")),
    ("Equal-None", lambda m: m.validate.Equal(None)),
    ("Regexp-str", lambda m: m.validate.Regexp(r"^\d+$")),
    ("Regexp-flags", lambda m: m.validate.Regexp(r"^[a-z]+$", re.IGNORECASE)),
    ("Regexp-compiled", lambda m: m.validate.Regexp(re.compile(r"a.c", re.S), error="{input} !~ {regex}")),
    ("Regexp-bytes", lambda m: m.validate.Regexp(rb"^ab")),
    ("Regexp-unicode", lambda m: m.validate.Regexp(r"^\w+$")),
    ("Predicate", lambda m: m.validate.Predicate("isdigit")),
    ("Predicate-kwargs", lambda m: m.validate.Predicate("startswith", prefix="a") if False else
        m.validate.Predicate("isidentifier", error="{input} {method}")),
    ("NoneOf", lambda m: m.validate.NoneOf([1, "a", None])),
    ("NoneOf-error", lambda m: m.validate.NoneOf("xyz", error="{input} in {values}")),
    ("OneOf", lambda m: m.validate.OneOf([1, 2, "a"])),
    ("OneOf-labels", lambda m: m.validate.OneOf([1, 2], labels=["one", "two"], error="{input}|{choices}|{labels}")),
    ("OneOf-str", lambda m: m.validate.OneOf("abc")),
    ("OneOf-set", lambda m: m.validate.OneOf(frozenset({3}))),
    ("ContainsOnly", lambda m: m.validate.ContainsOnly([1, 2, 3])),
    ("ContainsOnly-error", lambda m: m.validate.ContainsOnly("ab", error="{input} / {choices}")),
    ("ContainsNoneOf", lambda m: m.validate.ContainsNoneOf([1, 2])),
    ("ContainsNoneOf-error", lambda m: m.validate.ContainsNoneOf("ab", error="{input} / {values}")),
    ("Email", lambda m: m.validate.Email()),
    ("Email-error", lambda m: m.validate.Email(error="{input} bad")),
    ("URL", lambda m: m.validate.URL()),
    ("URL-relative", lambda m: m.validate.URL(relative=True)),
    ("URL-relative-only", lambda m: m.validate.URL(relative=True, absolute=False)),
    ("URL-no-tld", lambda m: m.validate.URL(require_tld=False)),
    ("URL-schemes", lambda m: m.validate.URL(schemes=["FILE", "s3"])),
    ("URL-error", lambda m: m.validate.URL(error="{input}?")),
    ("And", lambda m: m.validate.And(m.validate.Range(1, 5), m.validate.OneOf([2, 3, 9]))),
    ("And-empty", lambda m: m.validate.And()),
    ("And-callables", lambda m: m.validate.And(lambda v: False, _raises_dict(m), _raises_kwargs(m))),
]


def _raises_dict(m):
    def v(value):
        raise m.ValidationError({"k": ["dict-msg"]})

    return v


def _raises_kwargs(m):
    def v(value):
        raise m.ValidationError(["a", "b"], code=7)

    return v


EXTRA_INPUTS = [
    "", "12", "1234", "abc", "ABC", "a\nc", "x", "y", "b", "z", "a.c", "ab\n", "_id", "9x",
    "user@example.com", "user@sub.example.co.uk", "user.name+tag@xn--80ak6aa92e.com", "üñí@cödé.org",
    "a@b.c", "@example.com", "user@", "user@@example.com", "user@-example.com", "user@exa_mple.com",
    "\"john..doe\"@example.org", "user@[256.1.1.1]", "user@[1.2.3.4]", "user@localhost.",
    "x" * 65 + "@example.com",
    "http://a.b", "http://localhost:8000", "http://127.0.0.1/", "http://[::1]:80/x", "http://[fe80::1]",
    "HTTP://EXAMPLE.COM", "http://exa mple.com", "http://example", "http://-example.com",
    "http://example.com:99999", "http://user@example.com", "https://ex.com/path with space",
    "s3://bucket/key", "file:///tmp/x", "file://host/x", "FILE:///X", "mailto:x@y.z",
    "ftp://ftp.example.com/a", "http://例子.测试", "http://xn--fsqu00a.xn--0zwm56d",
    "?q=1", "#frag", "/", "path/only", "http://", "://example.com", "http://.com",
    [1, 2], [1, 5], [], [4], (1,), "aab", "aaa", "cd",
    b"", b"abc", b"x",
]


def _call_all(m, factory):
    v = factory(m)
    out = []
    inputs = V.load_values() + EXTRA_INPUTS
    for i, x in enumerate(inputs):
        out.append((i, m.capture(v, x)))
    r = repr(v)
    out.append(("repr", r if " at 0x" not in r else r.split(" at 0x")[0]))
    out.append(("error", getattr(v, "error", "<none>")))
    for a in ("min", "max", "min_inclusive", "max_inclusive", "equal", "comparable", "method", "kwargs",
              "choices_text", "labels_text", "values_text", "relative", "absolute", "require_tld",
              "message_min", "message_max", "message_all", "message_equal"):
        if hasattr(v, a):
            out.append((a, getattr(v, a)))
    if hasattr(v, "schemes"):
        out.append(("schemes", sorted(v.schemes)))
    if hasattr(v, "regex"):
        out.append(("regex", v.regex.pattern, v.regex.flags))
    return out


@pytest.mark.parametrize("factory", [f for _, f in VALIDATORS], ids=[i for i, _ in VALIDATORS])
def test_validator_call(factory):
    harness.assert_same(_call_all, factory)


@pytest.mark.parametrize("factory", [f for _, f in VALIDATORS], ids=[i for i, _ in VALIDATORS])
def test_validator_in_field(factory):
    def sc(m):
        S = m.Schema.from_dict(
            {
                "f": m.fields.Raw(validate=factory(m)),
                "g": m.fields.Raw(validate=[factory(m), factory(m)]),
                "l": m.fields.List(m.fields.Raw(validate=factory(m))),
            }
        )
        s = S()
        res = []
        for x in V.load_values()[:80] + EXTRA_INPUTS:
            res.append(m.capture(s.load, {"f": x, "g": x, "l": [x, x]}))
        return res

    harness.assert_same(sc)


def sc_validator_ctor_errors(m):
    return [
        m.capture(m.validate.Length, 1, 2, equal=3),
        m.capture(m.validate.Length, equal=1, max=1),
        m.capture(m.validate.URL, relative=False, absolute=False),
        m.capture(m.validate.Regexp, 123),
        m.capture(m.validate.Regexp, "("),
        m.capture(m.validate.OneOf, 5),
        m.capture(m.validate.NoneOf, None),
        m.capture(lambda: m.validate.OneOf([V.BadStr()])),
        m.capture(m.validate.Validator),
        m.capture(m.validate.Predicate("nope"), "x"),
        m.capture(m.validate.Predicate("startswith", prefix="a"), "abc"),
        m.capture(m.validate.Predicate("startswith"), "abc"),
    ]


def sc_oneof_options(m):
    v = m.validate.OneOf([1, 2, 3], labels=["one", "two"])
    w = m.validate.OneOf(list(V.Color), labels=("R", "G", "B", "extra"))
    return [
        list(v.options()),
        list(v.options(valuegetter=lambda x: x * 10)),
        list(w.options(valuegetter="name")),
        list(w.options()),
        m.capture(lambda: list(m.validate.OneOf([1]).options(valuegetter="nope"))),
    ]


def sc_validator_returning_false_does_not_fail(m):
    class S(m.Schema):
        a = m.fields.Int(validate=lambda v: False)
        b = m.fields.Int(validate=[lambda v: None, lambda v: 0, lambda v: v > 100])
        c = m.fields.Int(validate=lambda v: (_ for _ in ()).throw(m.ValidationError("thrown")))

    return [m.capture(S().load, {"a": 1, "b": 2}), m.capture(S().load, {"c": 1})]


def sc_validator_class_and_callable_objects(m):
    class MultipleOf(m.validate.Validator):
        error = "Not a multiple of {n}"

        def __init__(self, n):
            self.n = n

        def _repr_args(self):
            return f"n={self.n}"

        def __call__(self, value):
            if value % self.n:
                raise m.ValidationError(self.error.format(n=self.n))
            return value

    class CallableObj:
        def __call__(self, value):
            m.rec("CallableObj", value)
            if value == 13:
                raise m.ValidationError("unlucky", field_name="ignored_in_field_ctx")

    class S(m.Schema):
        a = m.fields.Int(validate=[MultipleOf(3), CallableObj()])
        b = m.fields.Int(validate=m.validate.And(MultipleOf(2), m.validate.Range(max=5)))

    return [
        m.capture(S().load, {"a": 4, "b": 7}),
        m.capture(S().load, {"a": 13, "b": 6}),
        S().load({"a": 9, "b": 4}),
        repr(MultipleOf(3)),
        m.capture(S().load, {"a": "x"}),
    ]


def sc_validator_raising_non_validation_error(m):
    class S(m.Schema):
        a = m.fields.Int(validate=lambda v: 1 / 0)
        b = m.fields.Str(validate=m.validate.Length(min=1))

    return [m.capture(S().load, {"a": 1}), m.capture(S().load, {"b": 5}), m.capture(S().load, {"b": None})]


def sc_range_comparison_type_errors(m):
    return [
        m.capture(m.validate.Range(1, 2), "x"),
        m.capture(m.validate.Range("a"), 1),
        m.capture(m.validate.Length(1), 5),
        m.capture(m.validate.ContainsOnly([1]), 5),
        m.capture(m.validate.ContainsNoneOf([1]), None),
        m.capture(m.validate.OneOf([[1]]), {}),
        m.capture(m.validate.NoneOf([[1]]), {}),
        m.capture(m.validate.Email(), 5),
        m.capture(m.validate.URL(), 5),
        m.capture(m.validate.URL(), None),
        m.capture(m.validate.Regexp("a"), 5),
        m.capture(m.validate.Regexp("a"), b"a"),
        m.capture(m.validate.Equal(1), V.Unhashable()),
    ]


test_scenario = harness.collect(globals())
