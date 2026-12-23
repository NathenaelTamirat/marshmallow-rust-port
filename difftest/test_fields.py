"""Field-kind x constructor-option matrix.

For every built-in field kind and option combination, the scenario

* dumps ``{"f": v}`` for ~150 typical and adversarial values ``v``,
* loads ``{"f": v}`` for the same values,
* calls ``field.deserialize(v)`` and ``field._serialize(v, "f", obj)`` directly,
* calls ``schema.validate({"f": v})``,

capturing results/exceptions per value, and compares port vs reference.
"""

from __future__ import annotations

import datetime as dt
import decimal

import pytest

import harness
import values as V


def _num_sub(m, base, nt):
    return type("MyNumber", (base,), {"num_type": nt})


def _mapping_sub(m):
    import collections

    return type("ODict", (m.fields.Mapping,), {"mapping_type": collections.OrderedDict})


# (id, factory(m) -> Field)
FACTORIES = [
    # Raw / String
    ("Raw", lambda m: m.fields.Raw()),
    ("Raw-allow_none", lambda m: m.fields.Raw(allow_none=True)),
    ("String", lambda m: m.fields.String()),
    ("Str-alias", lambda m: m.fields.Str()),
    ("String-allow_none", lambda m: m.fields.String(allow_none=True)),
    ("String-required", lambda m: m.fields.String(required=True)),
    ("String-load_default", lambda m: m.fields.String(load_default="dflt")),
    ("String-load_default-None", lambda m: m.fields.String(load_default=None)),
    ("String-load_default-callable", lambda m: m.fields.String(load_default=lambda: "c")),
    ("String-dump_default", lambda m: m.fields.String(dump_default="dd")),
    ("String-dump_default-callable", lambda m: m.fields.String(dump_default=lambda: "cd")),
    ("String-error_messages", lambda m: m.fields.String(error_messages={"invalid": "Bad {input}", "null": "N!"})),
    ("String-metadata", lambda m: m.fields.String(metadata={"doc": "x"})),
    ("String-validate-Length", lambda m: m.fields.String(validate=m.validate.Length(min=1, max=3))),
    (
        "String-validate-list",
        lambda m: m.fields.String(validate=[m.validate.Length(max=5), m.validate.Regexp(r"^[a-z]*$")]),
    ),
    ("String-pre_post_load", lambda m: m.fields.String(pre_load=str.strip, post_load=[str.upper, lambda s: s + "!"])),
    ("String-pre_load-list", lambda m: m.fields.String(pre_load=[lambda v: v, str])),
    # Numbers
    ("Integer", lambda m: m.fields.Integer()),
    ("Int-alias", lambda m: m.fields.Int()),
    ("Integer-strict", lambda m: m.fields.Integer(strict=True)),
    ("Integer-as_string", lambda m: m.fields.Integer(as_string=True)),
    ("Integer-strict-as_string", lambda m: m.fields.Integer(strict=True, as_string=True)),
    ("Integer-validate-Range", lambda m: m.fields.Integer(validate=m.validate.Range(0, 100))),
    ("Float", lambda m: m.fields.Float()),
    ("Float-allow_nan", lambda m: m.fields.Float(allow_nan=True)),
    ("Float-as_string", lambda m: m.fields.Float(as_string=True)),
    ("Float-allow_nan-as_string", lambda m: m.fields.Float(allow_nan=True, as_string=True)),
    ("Decimal", lambda m: m.fields.Decimal()),
    ("Decimal-places2", lambda m: m.fields.Decimal(places=2)),
    ("Decimal-places0-ROUND_UP", lambda m: m.fields.Decimal(0, rounding=decimal.ROUND_UP)),
    ("Decimal-places3-ROUND_DOWN", lambda m: m.fields.Decimal(places=3, rounding=decimal.ROUND_DOWN)),
    ("Decimal-allow_nan", lambda m: m.fields.Decimal(allow_nan=True)),
    ("Decimal-as_string", lambda m: m.fields.Decimal(as_string=True)),
    ("Decimal-all", lambda m: m.fields.Decimal(1, decimal.ROUND_HALF_EVEN, allow_nan=True, as_string=True)),
    ("Number-subclass-int", lambda m: _num_sub(m, m.fields.Number, int)()),
    ("Number-subclass-float-as_string", lambda m: _num_sub(m, m.fields.Number, float)(as_string=True)),
    # Boolean
    ("Boolean", lambda m: m.fields.Boolean()),
    ("Bool-alias", lambda m: m.fields.Bool()),
    ("Boolean-custom", lambda m: m.fields.Boolean(truthy={"yes", 2}, falsy={"no"})),
    ("Boolean-truthy-empty", lambda m: m.fields.Boolean(truthy=set())),
    ("Boolean-falsy-only", lambda m: m.fields.Boolean(falsy=["nope"])),
    # UUID
    ("UUID", lambda m: m.fields.UUID()),
    # Temporal
    ("DateTime", lambda m: m.fields.DateTime()),
    ("DateTime-iso8601", lambda m: m.fields.DateTime("iso8601")),
    ("DateTime-rfc", lambda m: m.fields.DateTime(format="rfc")),
    ("DateTime-rfc822", lambda m: m.fields.DateTime(format="rfc822")),
    ("DateTime-timestamp", lambda m: m.fields.DateTime(format="timestamp")),
    ("DateTime-timestamp_ms", lambda m: m.fields.DateTime(format="timestamp_ms")),
    ("DateTime-strftime", lambda m: m.fields.DateTime(format="%Y-%m-%d %H:%M")),
    ("DateTime-strftime-tz", lambda m: m.fields.DateTime(format="%Y-%m-%dT%H:%M:%S%z")),
    ("DateTime-strftime-weird", lambda m: m.fields.DateTime(format="%d/%m/%Y")),
    ("NaiveDateTime", lambda m: m.fields.NaiveDateTime()),
    ("NaiveDateTime-tz", lambda m: m.fields.NaiveDateTime(timezone=dt.UTC)),
    ("NaiveDateTime-rfc-tz", lambda m: m.fields.NaiveDateTime("rfc", timezone=V.PLUS3)),
    ("AwareDateTime", lambda m: m.fields.AwareDateTime()),
    ("AwareDateTime-default_tz", lambda m: m.fields.AwareDateTime(default_timezone=dt.UTC)),
    ("AwareDateTime-zoneinfo", lambda m: m.fields.AwareDateTime(default_timezone=V.CHICAGO)),
    ("AwareDateTime-timestamp", lambda m: m.fields.AwareDateTime("timestamp", default_timezone=dt.UTC)),
    ("Date", lambda m: m.fields.Date()),
    ("Date-iso8601", lambda m: m.fields.Date("iso8601")),
    ("Date-format", lambda m: m.fields.Date("%d/%m/%Y")),
    ("Time", lambda m: m.fields.Time()),
    ("Time-iso8601", lambda m: m.fields.Time("iso8601")),
    ("Time-format", lambda m: m.fields.Time("%H:%M")),
    ("TimeDelta", lambda m: m.fields.TimeDelta()),
    *[(f"TimeDelta-{p}", (lambda p: lambda m: m.fields.TimeDelta(p))(p)) for p in
      ("weeks", "days", "hours", "minutes", "seconds", "milliseconds", "microseconds", "DAYS")],
    # Containers
    ("List-Int", lambda m: m.fields.List(m.fields.Int())),
    ("List-Str-class", lambda m: m.fields.List(m.fields.Str)),
    ("List-Int-allow_none-inner", lambda m: m.fields.List(m.fields.Int(allow_none=True))),
    ("List-List-Int", lambda m: m.fields.List(m.fields.List(m.fields.Int()))),
    ("List-validate", lambda m: m.fields.List(m.fields.Int(), validate=m.validate.Length(max=2))),
    ("Tuple-Int-Str", lambda m: m.fields.Tuple((m.fields.Int(), m.fields.Str()))),
    ("Tuple-classes", lambda m: m.fields.Tuple([m.fields.Int, m.fields.Float])),
    ("Tuple-1", lambda m: m.fields.Tuple((m.fields.Raw(),))),
    ("Dict", lambda m: m.fields.Dict()),
    ("Dict-keys-values", lambda m: m.fields.Dict(keys=m.fields.Str(), values=m.fields.Int())),
    ("Dict-values-only", lambda m: m.fields.Dict(values=m.fields.Int())),
    ("Dict-keys-only", lambda m: m.fields.Dict(keys=m.fields.Str(validate=m.validate.OneOf(["a", "k"])))),
    ("Dict-values-List", lambda m: m.fields.Dict(values=m.fields.List(m.fields.Int()))),
    ("Mapping-OrderedDict-subclass", lambda m: _mapping_sub(m)(keys=m.fields.Str(), values=m.fields.Raw())),
    ("Mapping-OrderedDict-plain", lambda m: _mapping_sub(m)()),
    # String specialisations
    ("Url", lambda m: m.fields.Url()),
    ("URL-alias", lambda m: m.fields.URL()),
    ("Url-relative", lambda m: m.fields.Url(relative=True)),
    ("Url-relative-only", lambda m: m.fields.Url(relative=True, absolute=False)),
    ("Url-schemes", lambda m: m.fields.Url(schemes={"FTP", "file"})),
    ("Url-require_tld-False", lambda m: m.fields.Url(require_tld=False)),
    ("Url-error", lambda m: m.fields.Url(error_messages={"invalid": "Bad url {input}"})),
    ("Email", lambda m: m.fields.Email()),
    ("Email-error", lambda m: m.fields.Email(error_messages={"invalid": "{input} is no email"})),
    # IP
    ("IP", lambda m: m.fields.IP()),
    ("IP-exploded", lambda m: m.fields.IP(exploded=True)),
    ("IPv4", lambda m: m.fields.IPv4()),
    ("IPv6", lambda m: m.fields.IPv6()),
    ("IPv6-exploded", lambda m: m.fields.IPv6(exploded=True)),
    ("IPInterface", lambda m: m.fields.IPInterface()),
    ("IPInterface-exploded", lambda m: m.fields.IPInterface(exploded=True)),
    ("IPv4Interface", lambda m: m.fields.IPv4Interface()),
    ("IPv6Interface", lambda m: m.fields.IPv6Interface()),
    # Enum
    ("Enum-name", lambda m: m.fields.Enum(V.Color)),
    ("Enum-by_value", lambda m: m.fields.Enum(V.Color, by_value=True)),
    ("Enum-by_value-Integer", lambda m: m.fields.Enum(V.Color, by_value=m.fields.Integer)),
    ("Enum-by_value-String-inst", lambda m: m.fields.Enum(V.Shade, by_value=m.fields.String())),
    ("Enum-None-member", lambda m: m.fields.Enum(V.Nullish, by_value=True)),
    ("Enum-None-member-allow_none-False", lambda m: m.fields.Enum(V.Nullish, by_value=True, allow_none=False)),
    ("Enum-IntEnum-by_value", lambda m: m.fields.Enum(V.Level, by_value=True)),
    # Function / Constant
    ("Function-serialize", lambda m: m.fields.Function(lambda obj: repr(type(obj).__name__))),
    ("Function-both", lambda m: m.fields.Function(lambda obj: 1, deserialize=lambda v: ("D", v))),
    ("Function-deserialize-only", lambda m: m.fields.Function(deserialize=lambda v: [v])),
    ("Function-none", lambda m: m.fields.Function()),
    ("Constant", lambda m: m.fields.Constant(42)),
    ("Constant-None", lambda m: m.fields.Constant(None)),
    ("Constant-required", lambda m: m.fields.Constant("c", required=True)),
    # generic options on a few kinds
    ("Int-data_key", lambda m: m.fields.Int(data_key="F")),
    ("Int-attribute", lambda m: m.fields.Int(attribute="g")),
    ("Int-dotted-attribute", lambda m: m.fields.Int(attribute="g.h")),
    ("Int-load_only", lambda m: m.fields.Int(load_only=True)),
    ("Int-dump_only", lambda m: m.fields.Int(dump_only=True)),
    ("Int-allow_none-False-load_default-None", lambda m: m.fields.Int(load_default=None, allow_none=False)),
    ("DateTime-dump_default-callable", lambda m: m.fields.DateTime(dump_default=lambda: V.DT_UTC)),
    ("Float-validate-lambda-False", lambda m: m.fields.Float(validate=lambda v: False)),
    ("Float-validate-OneOf", lambda m: m.fields.Float(validate=m.validate.OneOf([1.5, 2.0]))),
]


def _value_ops(m, factory):
    """Run every op for every value; returns a list of per-value outcome tuples."""
    field = factory(m)
    S = m.Schema.from_dict({"f": field})
    s = S()
    bound = s.fields.get("f") or s.declared_fields["f"]
    results = []
    for i, v in enumerate(V.dump_values()):
        results.append(("dump", i, m.capture(s.dump, {"f": v, "g": v})))
    for i, v in enumerate(V.dump_values()):
        results.append(("dump-obj", i, m.capture(s.dump, V.Obj(f=v, g=V.Obj(h=v)))))
    for i, v in enumerate(V.load_values()):
        results.append(("load", i, m.capture(s.load, {"f": v, "F": v})))
    for i, v in enumerate(V.load_values()):
        results.append(("validate", i, m.capture(s.validate, {"f": v, "F": v})))
    for i, v in enumerate(V.load_values()):
        results.append(("deserialize", i, m.capture(bound.deserialize, v, "f", {"f": v})))
    for i, v in enumerate(V.load_values()):
        results.append(("_serialize", i, m.capture(bound._serialize, v, "f", {"f": v})))
    results.append(("load-missing", m.capture(s.load, {})))
    results.append(("dump-missing", m.capture(s.dump, {})))
    results.append(("dump-missing-obj", m.capture(s.dump, V.Obj())))
    results.append(("deserialize-missing", m.capture(bound.deserialize, m.missing)))
    results.append(("serialize-missing", m.capture(bound.serialize, "f", {})))
    results.append(("repr-type", type(bound).__name__, bound.name, bound.parent is s, bound.root is s))
    return results


@pytest.mark.parametrize("factory", [f for _, f in FACTORIES], ids=[i for i, _ in FACTORIES])
def test_field_matrix(factory):
    harness.assert_same(_value_ops, factory)


def _many_ops(m, factory):
    """Same field inside many=True load/dump with mixed valid/invalid items."""
    S = m.Schema.from_dict({"f": factory(m)})
    vals = V.load_values()[:60]
    return [
        m.capture(S(many=True).load, [{"f": v} for v in vals]),
        m.capture(S(many=True).dump, [{"f": v} for v in V.dump_values()[:60]]),
        m.capture(S().validate, [{"f": v} for v in vals], many=True),
    ]


@pytest.mark.parametrize("factory", [f for _, f in FACTORIES], ids=[i for i, _ in FACTORIES])
def test_field_matrix_many(factory):
    harness.assert_same(_many_ops, factory)


# ------------------------------------------------------------------ constructor errors

CTOR_ERRORS = [
    ("required+load_default", lambda m: m.fields.Int(required=True, load_default=1)),
    ("bad-validate", lambda m: m.fields.Int(validate=1)),
    ("bad-validate-str", lambda m: m.fields.Int(validate="abc")),
    ("bad-pre_load", lambda m: m.fields.Int(pre_load=3)),
    ("bad-post_load", lambda m: m.fields.Int(post_load=object())),
    ("List-bad-inner", lambda m: m.fields.List(int)),
    ("List-bad-inner-inst", lambda m: m.fields.List("x")),
    ("Tuple-not-collection", lambda m: m.fields.Tuple(m.fields.Int())),
    ("Tuple-bad-elements", lambda m: m.fields.Tuple([int])),
    ("Dict-bad-keys", lambda m: m.fields.Dict(keys=str)),
    ("Dict-bad-values", lambda m: m.fields.Dict(values=1)),
    ("TimeDelta-bad-precision", lambda m: m.fields.TimeDelta("fortnights")),
    ("Enum-bad-by_value", lambda m: m.fields.Enum(V.Color, by_value=int)),
    ("Url-error-not-str", lambda m: m.fields.Url(error_messages={"invalid": ["x"]})),
    ("Email-error-not-str", lambda m: m.fields.Email(error_messages={"invalid": {"a": 1}})),
    ("Nested-only-str", lambda m: m.fields.Nested(m.Schema, only="abc")),
    ("Nested-exclude-str", lambda m: m.fields.Nested(m.Schema, exclude="abc")),
    ("Nested-only-set", lambda m: m.fields.Nested(m.Schema, only={"a"})),
    ("Function-not-callable", lambda m: m.fields.Function("nope")),
    ("Number-abstract", lambda m: m.fields.Number()),
    ("Mapping-abstract", lambda m: m.fields.Mapping()),
    ("Field-positional", lambda m: m.fields.Field(1)),
    ("Url-both-false", lambda m: m.fields.Url(relative=False, absolute=False)),
    ("Decimal-bad-places", lambda m: m.fields.Decimal(places="x")),
]


@pytest.mark.parametrize("factory", [f for _, f in CTOR_ERRORS], ids=[i for i, _ in CTOR_ERRORS])
def test_constructor_errors(factory):
    def sc(m):
        out = m.capture(factory, m)
        return out if not out.ok else ("ok", type(out.value).__name__)

    harness.assert_same(sc)


def test_field_attributes_after_construction():
    """Public attributes of fields after construction and binding."""

    def sc(m):
        res = []
        for name, factory in FACTORIES:
            f = factory(m)
            attrs = {}
            for a in (
                "dump_default", "load_default", "attribute", "data_key", "required", "allow_none",
                "load_only", "dump_only", "metadata", "error_messages", "as_string", "strict",
                "allow_nan", "places", "rounding", "truthy", "falsy", "format", "timezone",
                "default_timezone", "precision", "exploded", "relative", "absolute", "require_tld",
                "by_value", "choices_text", "constant", "only", "exclude", "many", "unknown",
                "serialize_method_name", "deserialize_method_name", "pre_load", "post_load",
            ):
                if hasattr(f, a):
                    v = getattr(f, a)
                    attrs[a] = v if not callable(v) or isinstance(v, type) else "<callable>"
            attrs["n_validators"] = len(f.validators)
            attrs["validator_types"] = [type(x).__name__ for x in f.validators]
            attrs["repr_prefix"] = repr(f).split("(")[0]
            res.append((name, attrs))
        return res

    harness.assert_same(sc)


def test_field_repr_and_validator_repr():
    def sc(m):
        out = []
        for name, factory in FACTORIES:
            f = factory(m)
            if "lambda" in repr(f) or "function" in repr(f) or " at 0x" in repr(f):
                continue
            out.append((name, repr(f)))
        return out

    harness.assert_same(sc)
