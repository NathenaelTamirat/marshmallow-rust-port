"""Differential cases: every case is executed by the port (native engine active) and by the
original marshmallow 4.4.0 (`.venv-ref`), and the printed outcomes must be identical.

`python diff_cases.py` prints one JSON object {case_name: outcome_repr}.
"""
# ruff: noqa
import collections
import datetime as dt
import decimal
import enum
import ipaddress
import json
import math
import sys
import uuid

from marshmallow import (
    EXCLUDE,
    INCLUDE,
    RAISE,
    Schema,
    ValidationError,
    fields,
    post_dump,
    post_load,
    pre_dump,
    pre_load,
    validate,
    validates,
    validates_schema,
)

CASES = {}


def case(fn):
    CASES[fn.__name__] = fn
    return fn


def norm(v):
    """repr that is stable across processes (no addresses)."""
    if isinstance(v, dict):
        return "%s{%s}" % (type(v).__name__, ", ".join(f"{norm(k)}: {norm(x)}" for k, x in v.items()))
    if isinstance(v, list):
        return "[" + ", ".join(norm(x) for x in v) + "]"
    if isinstance(v, tuple):
        return "(" + ", ".join(norm(x) for x in v) + ",)"
    if isinstance(v, set):
        return "{" + ", ".join(sorted(norm(x) for x in v)) + "}"
    if isinstance(v, float) and math.isnan(v):
        return "nan"
    if isinstance(v, (dt.datetime, dt.time)):
        return f"{type(v).__name__}({v.isoformat()}, tz={v.tzinfo!r}, fold={v.fold})"
    if isinstance(v, dt.timezone):
        return repr(v)
    if isinstance(v, enum.Enum):
        return f"{type(v).__name__}.{v.name}"
    return f"{type(v).__name__}:{v!r}"


def outcome(fn):
    try:
        r = fn()
    except ValidationError as e:
        return f"ValidationError(messages={norm(e.messages)}, valid_data={norm(e.valid_data)}, data={norm(e.data)}, field_name={e.field_name!r}, kwargs={norm(e.kwargs)}, ctx={type(e.__context__).__name__}, cause={type(e.__cause__).__name__})"
    except RecursionError as e:
        return "RecursionError"
    except Exception as e:
        return f"{type(e).__name__}({e})"
    return norm(r)


# ----------------------------------------------------------------- basic shapes


class Basic(Schema):
    id = fields.Int()
    name = fields.Str(required=True)
    score = fields.Float(allow_none=True)
    tags = fields.List(fields.Str())


@case
def basic_load_ok():
    return Basic().load({"id": "1", "name": "x", "score": None, "tags": ["a", b"b"]})


@case
def basic_load_errors():
    return Basic().load({"id": "z", "score": "q", "tags": ["a", 1, None]})


@case
def basic_unknown_raise_many_keys():
    return Basic().load({"name": "x", **{f"k{i}": i for i in range(40)}, 7: 1, (1, 2): 3})


@case
def basic_unknown_include():
    return Basic(unknown=INCLUDE).load({"name": "x", "zzz": 1, "aaa": 2})


@case
def basic_unknown_exclude():
    return Basic().load({"name": "x", "zzz": 1}, unknown=EXCLUDE)


@case
def basic_not_mapping():
    return Basic().load([1, 2])


@case
def basic_many_not_seq():
    return Basic(many=True).load({"name": "x"})


@case
def basic_many_mixed():
    return Basic(many=True).load([{"name": "x"}, 1, {"id": "q"}])


@case
def basic_many_no_index_errors():
    class S(Basic):
        class Meta:
            index_errors = False

    return S(many=True).load([{"name": "x"}, {"id": "q"}, {"id": "w"}])


@case
def basic_validate():
    return Basic().validate({"id": "z"})


@case
def basic_validate_many():
    return Basic().validate([{"id": "z"}, {"name": "ok"}], many=True)


@case
def basic_dump():
    class O:
        id = 1
        name = "n"
        score = 2.5
        tags = ("a", "b")

    return Basic().dump(O())


@case
def basic_dump_many_generator():
    return Basic(many=True).dump(({"id": i, "name": str(i)} for i in range(3)))


@case
def basic_dumps_loads():
    s = Basic()
    return (s.dumps({"id": 1, "name": "x"}), s.loads('{"id": 2, "name": "y"}'))


@case
def partial_true():
    return Basic().load({"id": 1}, partial=True)


@case
def partial_list():
    return Basic().load({"id": 1}, partial=("name",))


@case
def partial_false_kw():
    return Basic(partial=True).load({"id": 1}, partial=False)


# ----------------------------------------------------------------- data_key / attribute


class Keys(Schema):
    a = fields.Int(data_key="A")
    b = fields.Int(attribute="x.y")
    c = fields.Int(attribute="x.z", data_key="C")
    d = fields.Str(attribute="x")


@case
def keys_load():
    return Keys().load({"A": 1, "b": 2, "C": 3})


@case
def keys_set_value_conflict():
    return Keys().load({"b": 2, "d": "str"})


@case
def keys_dump():
    return Keys().dump({"a": 1, "x": {"y": 2, "z": 3}})


@case
def keys_unknown_with_data_key():
    return Keys().load({"a": 1, "A": 1})


# ----------------------------------------------------------------- defaults


def _cnt():
    _cnt.n += 1
    return _cnt.n


_cnt.n = 0


class Defaults(Schema):
    a = fields.Int(load_default=5, dump_default=6)
    b = fields.Int(load_default=_cnt, dump_default=_cnt)
    c = fields.Raw(load_default=None)
    d = fields.Str(dump_default="dd")


@case
def defaults_load():
    return Defaults().load({})


@case
def defaults_dump():
    return Defaults().dump({})


# ----------------------------------------------------------------- numbers


class MyNum(fields.Number):
    num_type = decimal.Decimal


class Nums(Schema):
    i = fields.Int()
    si = fields.Int(strict=True)
    f = fields.Float()
    fn = fields.Float(allow_nan=True)
    d = fields.Decimal()
    dp = fields.Decimal(places=2, as_string=True)
    dn = fields.Decimal(allow_nan=True)
    ias = fields.Int(as_string=True)
    n = MyNum()


NUM_INPUTS = [
    1, -1, 0, 2**70, "12", " 13 ", "1e3", "1.5", 1.5, True, False, None, "nan", "inf", float("inf"), float("nan"),
    "abc", [], {}, decimal.Decimal("1.234"), decimal.Decimal("NaN"), decimal.Decimal("sNaN"), "-0", b"7", "١٢",
    "1_000", 10**400, "0x10",
]


@case
def numbers_load_each():
    out = []
    s = Nums()
    for name in ["i", "si", "f", "fn", "d", "dp", "dn", "ias", "n"]:
        for v in NUM_INPUTS:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def numbers_dump_each():
    out = []
    s = Nums()
    for name in ["i", "f", "d", "dp", "ias", "n"]:
        for v in [1, 1.25, decimal.Decimal("2.345"), "7", None, True, 10**30]:
            out.append((name, outcome(lambda: s.dump({name: v}))))
    return out


# ----------------------------------------------------------------- bool / string / raw


class Misc(Schema):
    b = fields.Bool()
    bt = fields.Bool(truthy={"yes"}, falsy={"no"})
    be = fields.Bool(truthy=set())
    s = fields.Str()
    r = fields.Raw()
    c = fields.Constant(42)


@case
def misc_load_each():
    out = []
    s = Misc()
    for name in ["b", "bt", "be", "s", "r", "c"]:
        for v in [True, "true", "True", "1", 1, 0, "yes", "no", "off", "x", [1], {}, None, b"\xff", b"ok", 2]:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def misc_dump_each():
    out = []
    s = Misc()
    for name in ["b", "s", "r", "c"]:
        for v in [True, "x", 1, None, b"by"]:
            out.append((name, outcome(lambda: s.dump({name: v}))))
    return out


# ----------------------------------------------------------------- uuid / ip


class Ids(Schema):
    u = fields.UUID()
    ip = fields.IP()
    ip4 = fields.IPv4()
    ip6 = fields.IPv6()
    ipe = fields.IP(exploded=True)
    ifc = fields.IPInterface()
    ifc4 = fields.IPv4Interface()
    ifc6 = fields.IPv6Interface()


UUID_INPUTS = [
    "12345678-1234-5678-1234-567812345678", "{12345678-1234-5678-1234-567812345678}",
    "urn:uuid:12345678-1234-5678-1234-567812345678", "12345678123456781234567812345678",
    "12345678-1234-5678-1234-56781234567", "XYZ", "", b"0123456789abcdef", b"short", 5, None,
    uuid.UUID(int=7), "  12345678123456781234567812345678 ", "1234-5678-1234-5678-1234-5678-1234-5678",
    "١٢٣٤٥٦٧٨١٢٣٤٥٦٧٨١٢٣٤٥٦٧٨١٢٣٤٥٦٧٨",
]
IP_INPUTS = [
    "1.2.3.4", "001.2.3.4", "256.1.1.1", "::1", "fe80::1%eth0", "::ffff:1.2.3.4", "1.2.3.4/24", "1.2.3.4/255.255.0.0",
    "2001:db8::/32", "2001:db8::1/64", "x", "", b"1.2.3.4", 16909060, None, "1.2.3", " 1.2.3.4", "::", "0.0.0.0",
    "1:2:3:4:5:6:7:8", "1::2::3", "１.２.３.４",
]


@case
def ids_load_each():
    out = []
    s = Ids()
    for v in UUID_INPUTS:
        out.append(("u", outcome(lambda: s.load({"u": v}))))
    for name in ["ip", "ip4", "ip6", "ipe", "ifc", "ifc4", "ifc6"]:
        for v in IP_INPUTS:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def ids_dump_each():
    out = []
    s = Ids()
    for v in [uuid.UUID(int=0), uuid.UUID(int=2**128 - 1), "abc", None, 12]:
        out.append(outcome(lambda: s.dump({"u": v})))
    for v in ["1.2.3.4", "::1", "fe80::1%eth0", "2001:db8::1", "::ffff:1.2.3.4"]:
        a = ipaddress.ip_address(v)
        out.append(outcome(lambda: s.dump({"ip": a, "ipe": a})))
    for v in ["1.2.3.4/24", "2001:db8::1/64"]:
        a = ipaddress.ip_interface(v)
        out.append(outcome(lambda: s.dump({"ifc": a})))
    return out


# ----------------------------------------------------------------- temporal


class Times(Schema):
    dt_ = fields.DateTime()
    rfc = fields.DateTime(format="rfc")
    ts = fields.DateTime(format="timestamp")
    tsm = fields.DateTime(format="timestamp_ms")
    fmt = fields.DateTime(format="%Y-%m-%d %H:%M")
    naive = fields.NaiveDateTime()
    naive_tz = fields.NaiveDateTime(timezone=dt.timezone(dt.timedelta(hours=2)))
    aware = fields.AwareDateTime()
    aware_tz = fields.AwareDateTime(default_timezone=dt.timezone.utc)
    d = fields.Date()
    dfmt = fields.Date(format="%d/%m/%Y")
    t = fields.Time()
    td = fields.TimeDelta()
    tds = fields.TimeDelta(precision="seconds")
    tdh = fields.TimeDelta(precision="hours")
    tdus = fields.TimeDelta(precision="microseconds")
    tdw = fields.TimeDelta(precision="weeks")


DT_INPUTS = [
    "2020-01-02T03:04:05", "2020-01-02T03:04:05.123456", "2020-01-02T03:04:05.1Z", "2020-01-02T03:04:05+05:30",
    "2020-01-02T03:04:05-00:00", "2020-01-02", "20200102T030405", "2020-W01-1", "2020-01-02 03:04", "2020-01-02T24:00",
    "2020-13-01", "garbage", "", 1577934245, 1577934245.5, "1577934245", -1, 1e20, float("nan"), True, None,
    "Thu, 02 Jan 2020 03:04:05 +0000", "Thu, 02 Jan 2020 03:04:05 -0000", "02 Jan 2020 03:04:05 GMT", "02/01/2020",
    "2020-01-02T03:04:05,5", "03:04:05", "03:04:05.123+01:00", "03:04", "25:00", dt.datetime(2020, 1, 2),
    dt.date(2020, 1, 2), dt.time(1, 2), "2020-01-02T03:04:05.1234567", "0001-01-01T00:00:00", "9999-12-31T23:59:59.999999",
]


@case
def times_load_each():
    out = []
    s = Times()
    for name in Times._declared_fields:
        for v in DT_INPUTS:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


DT_VALUES = [
    dt.datetime(2020, 1, 2, 3, 4, 5),
    dt.datetime(2020, 1, 2, 3, 4, 5, 123456),
    dt.datetime(2020, 1, 2, 3, 4, 5, tzinfo=dt.timezone.utc),
    dt.datetime(2020, 1, 2, 3, 4, 5, 7, tzinfo=dt.timezone(dt.timedelta(hours=-3, minutes=-30, seconds=-5, microseconds=-1))),
    dt.datetime(1, 1, 1),
    dt.datetime(9999, 12, 31, 23, 59, 59, 999999),
    dt.datetime(1970, 1, 1),
    dt.datetime(1969, 12, 31, 23, 59, 59, 500000),
    dt.datetime(2020, 1, 2, 3, 4, 5, fold=1),
]


@case
def times_dump_each():
    out = []
    s = Times()
    for name in ["dt_", "rfc", "ts", "tsm", "fmt", "naive", "aware"]:
        for v in DT_VALUES + [None, "x"]:
            out.append((name, outcome(lambda: s.dump({name: v}))))
    for v in [dt.date(2020, 1, 2), dt.date(1, 1, 1), dt.datetime(2020, 1, 2, 3, 4), None]:
        out.append(("d", outcome(lambda: s.dump({"d": v, "dfmt": v}))))
    for v in [dt.time(1, 2, 3), dt.time(1, 2, 3, 4), dt.time(0, 0), dt.time(1, 2, tzinfo=dt.timezone(dt.timedelta(hours=1)))]:
        out.append(("t", outcome(lambda: s.dump({"t": v}))))
    for v in [dt.timedelta(days=1, seconds=2, microseconds=3), dt.timedelta(0), dt.timedelta(microseconds=-1), dt.timedelta.max, None, 5]:
        out.append(("td", outcome(lambda: s.dump({"td": v, "tds": v, "tdh": v, "tdus": v, "tdw": v}))))
    return out


@case
def timedelta_load_each():
    out = []
    s = Times()
    for name in ["td", "tds", "tdh", "tdus", "tdw"]:
        for v in [1, 1.5, "2", "x", True, None, 1e30, float("nan"), float("inf"), -1, dt.timedelta(1), 10**20, "1e3", 0.0000001]:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


# ----------------------------------------------------------------- validators


class Val(Schema):
    rng = fields.Int(validate=validate.Range(min=1, max=10))
    rng_x = fields.Float(validate=validate.Range(min=1, max=10, min_inclusive=False, max_inclusive=False, error="{input} not in ({min}, {max})"))
    ln = fields.Str(validate=validate.Length(min=2, max=4))
    ln_eq = fields.List(fields.Int(), validate=validate.Length(equal=2))
    eq = fields.Str(validate=validate.Equal("a"))
    rx = fields.Str(validate=validate.Regexp(r"^\d+$"))
    pred = fields.Str(validate=validate.Predicate("isupper"))
    none_of = fields.Str(validate=validate.NoneOf(["x", "y"]))
    one_of = fields.Str(validate=validate.OneOf(["a", "b"], labels=["A", "B"]))
    c_only = fields.List(fields.Str(), validate=validate.ContainsOnly(["a", "b"]))
    c_none = fields.List(fields.Str(), validate=validate.ContainsNoneOf(["x"]))
    url = fields.Str(validate=validate.URL())
    url_rel = fields.Str(validate=validate.URL(relative=True, require_tld=False, schemes={"ftp", "http"}))
    url_rel_only = fields.Str(validate=validate.URL(relative=True, absolute=False))
    email = fields.Str(validate=validate.Email())
    multi = fields.Int(validate=[validate.Range(min=5), validate.OneOf([1, 2])])
    and_ = fields.Int(validate=validate.And(validate.Range(min=5), validate.Equal(1, error="must be {other}")))
    fn = fields.Int(validate=lambda v: v > 0)
    fn_raise = fields.Int(validate=lambda v: (_ for _ in ()).throw(ValidationError("bad", field_name="zz", extra=1)))
    fn_dict = fields.Int(validate=lambda v: (_ for _ in ()).throw(ValidationError({"k": ["v"]})))


VAL_INPUTS = {
    "rng": [0, 1, 10, 11, "5"],
    "rng_x": [1, 1.5, 10],
    "ln": ["a", "ab", "abcde"],
    "ln_eq": [[1], [1, 2]],
    "eq": ["a", "b"],
    "rx": ["123", "12a", "١٢"],
    "pred": ["AB", "ab"],
    "none_of": ["x", "z"],
    "one_of": ["a", "c"],
    "c_only": [["a"], ["a", "c"], []],
    "c_none": [["x"], ["y"]],
    "url": [
        "http://example.com", "https://www.example.com:8080/p?q=1#f", "ftp://x.org", "http://localhost", "http://localhost:8000",
        "http://1.2.3.4", "http://[::1]/", "example.com", "http://ex ample.com", "http://exa_mple.com", "http://例子.测试",
        "http://xn--fsqu00a.xn--0zwm56d", "http://-bad.com", "http://a.b-.com", "HTTP://EXAMPLE.COM", "http://user:pw@host.com",
        "http://example.com.", "", "http://", "file:///etc/passwd",
    ],
    "url_rel": ["/path", "http://intranet", "ftp://h", "https://example.com", "path"],
    "url_rel_only": ["/path", "http://example.com", "?q=1"],
    "email": [
        "a@b.com", "a.b+c@d-e.co.uk", "a@localhost", "a@[1.2.3.4]", "a@[IPv6:::1]", "@b.com", "a@", "a@b", "a b@c.com",
        "\"quoted\"@x.com", "ü@x.com", "a@ü.com", "a@b..com", "a" * 65 + "@x.com", "a@" + "b" * 64 + ".com",
    ],
    "multi": [1, 6, 3],
    "and_": [1, 6, 3],
    "fn": [1, 0, -1],
    "fn_raise": [1],
    "fn_dict": [1],
}


@case
def validators_each():
    out = []
    s = Val()
    for name, vals in VAL_INPUTS.items():
        for v in vals:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def validator_reprs():
    return [repr(v) for v in [validate.Range(1, 2), validate.Length(1), validate.OneOf([1]), validate.URL(), validate.Email()]]


# ----------------------------------------------------------------- hooks


class Hooks(Schema):
    a = fields.Int()
    b = fields.Int()

    @pre_load
    def pre(self, data, **kw):
        data = dict(data)
        data.setdefault("b", 0)
        data["kw"] = sorted(kw)
        data.pop("kw")
        return data

    @post_load
    def post(self, data, **kw):
        data["post"] = sorted(kw.items(), key=str)
        return data

    @pre_load(pass_collection=True)
    def pre_c(self, data, many, **kw):
        return data

    @post_load(pass_collection=True, pass_original=True)
    def post_c(self, data, original, many, **kw):
        if many:
            return {"n": len(data), "orig": len(original)}
        return data

    @validates("a")
    def val_a(self, value, data_key, **kw):
        if value == 13:
            raise ValidationError(f"unlucky {data_key}")

    @validates_schema
    def vs(self, data, **kw):
        if data.get("a") == data.get("b") and "a" in data:
            raise ValidationError("a==b", "b")

    @validates_schema(pass_original=True, skip_on_field_errors=False)
    def vs2(self, data, original, **kw):
        if original.get("boom"):
            raise ValidationError({"x": ["y"]})

    @validates_schema(pass_collection=True)
    def vs3(self, data, many, **kw):
        if many and len(data) > 2:
            raise ValidationError("too many")

    @pre_dump
    def pdump(self, obj, **kw):
        return obj

    @post_dump(pass_original=True)
    def pdump2(self, data, original, many, **kw):
        data["orig_type"] = type(original).__name__
        return data

    @post_dump(pass_collection=True)
    def pdump3(self, data, many, **kw):
        return {"wrapped": data} if many else data


@case
def hooks_load():
    return Hooks().load({"a": 1, "b": 2})


@case
def hooks_load_errors():
    return Hooks().load({"a": 13, "b": 13, "boom": 1, "zz": 1}, unknown=EXCLUDE)


@case
def hooks_load_field_error_skip():
    return Hooks().load({"a": "x", "b": 1, "boom": 1}, unknown=EXCLUDE)


@case
def hooks_load_many():
    return Hooks(many=True).load([{"a": 1}, {"a": 2}], unknown=EXCLUDE)


@case
def hooks_load_many_errors():
    return Hooks(many=True).load([{"a": 1, "b": 1}, {"a": 13}, {"a": 3}], unknown=EXCLUDE)


@case
def hooks_validate_many():
    return Hooks().validate([{"a": 1, "b": 1}, {"a": 13}], many=True)


@case
def hooks_dump():
    return Hooks().dump({"a": 1, "b": 2})


@case
def hooks_dump_many():
    return Hooks(many=True).dump([{"a": 1}, {"b": 2}])


class PreLoadFail(Schema):
    a = fields.Int()

    @pre_load
    def p(self, data, **kw):
        if data.get("mode") == "empty":
            raise ValidationError({})
        if data.get("mode") == "str":
            raise ValidationError("bad pre")
        if data.get("mode") == "other":
            raise KeyError("kk")
        return {"a": data.get("a")}


@case
def preload_fail_str():
    return PreLoadFail().load({"mode": "str"})


@case
def preload_fail_empty_unbound_local():
    return PreLoadFail().load({"mode": "empty"})


@case
def preload_fail_other_exc():
    return PreLoadFail().load({"mode": "other"})


class PostLoadFail(Schema):
    a = fields.Int()

    @post_load
    def p(self, data, **kw):
        raise ValidationError({"a": ["post"]})


@case
def postload_fail():
    return PostLoadFail().load({"a": 1})


class ValidatesMissing(Schema):
    a = fields.Int()

    @validates("nope")
    def v(self, value, **kw):
        pass


@case
def validates_missing_field():
    return ValidatesMissing().load({"a": 1})


class ValidatesPop(Schema):
    a = fields.Int()
    b = fields.Int(data_key="B")

    @validates("a", "b")
    def v(self, value, data_key, **kw):
        raise ValidationError(f"no {data_key}")


@case
def validates_pop_value():
    return ValidatesPop().load({"a": 1, "B": 2})


@case
def validates_pop_value_many():
    return ValidatesPop(many=True).load([{"a": 1}, {"B": 2}, {}])


class ZipMismatch(Schema):
    a = fields.Int()

    @pre_load(pass_collection=True)
    def drop(self, data, **kw):
        return data[:-1]

    @validates_schema(pass_original=True)
    def v(self, data, original, **kw):
        pass


@case
def validates_schema_zip_strict():
    return ZipMismatch(many=True).load([{"a": 1}, {"a": 2}])


class ZipLongest(Schema):
    a = fields.Int()

    @pre_load(pass_collection=True)
    def drop(self, data, **kw):
        return data[:-1]

    @post_load(pass_original=True)
    def p(self, data, original, **kw):
        return [data, original]


@case
def post_load_zip_longest():
    return ZipLongest(many=True).load([{"a": 1}, {"a": 2}])


class SchemaValFieldName(Schema):
    a = fields.Int(data_key="AA")
    b = fields.Int(load_only=True)

    @validates_schema
    def v(self, data, **kw):
        raise ValidationError("e1", "a")


@case
def schema_validator_field_name_data_key():
    return SchemaValFieldName().load({"AA": 1})


class UserExc(Schema):
    a = fields.Int(validate=lambda v: 1 / 0)


@case
def user_exception_propagates():
    return UserExc().load({"a": 1})


# ----------------------------------------------------------------- nested


class Inner(Schema):
    x = fields.Int(required=True)
    y = fields.Str()


class Outer(Schema):
    inner = fields.Nested(Inner)
    inners = fields.Nested(Inner, many=True)
    only = fields.Nested(Inner, only=("x",))
    excl = fields.Nested(Inner(exclude=("y",)))
    lst = fields.List(fields.Nested(Inner))
    by_name = fields.Nested("Inner")
    by_callable = fields.Nested(lambda: Inner(unknown=INCLUDE))
    pl = fields.Pluck(Inner, "x")
    pls = fields.Pluck(Inner, "x", many=True)
    raw = fields.Nested({"q": fields.Int()})
    unk = fields.Nested(Inner, unknown=EXCLUDE)


@case
def nested_load_ok():
    return Outer().load(
        {
            "inner": {"x": 1},
            "inners": [{"x": 1}, {"x": 2, "y": "s"}],
            "only": {"x": 3},
            "excl": {"x": 4},
            "lst": [{"x": 5}],
            "by_name": {"x": 6},
            "by_callable": {"x": 7, "extra": 1},
            "pl": 8,
            "pls": [9, 10],
            "raw": {"q": "11"},
            "unk": {"x": 1, "zz": 2},
        }
    )


@case
def nested_load_errors():
    return Outer().load(
        {
            "inner": {"y": 1},
            "inners": [{"x": "a"}, 5, {"y": "s"}],
            "only": {"x": 3, "y": "no"},
            "excl": "str",
            "lst": [{"x": 5}, {}],
            "by_name": [],
            "by_callable": {"x": "q"},
            "pl": "z",
            "pls": 5,
            "raw": {"q": "w"},
        }
    )


@case
def nested_partial_dotted():
    return Outer().load({"inner": {"y": "a"}, "inners": [{}]}, partial=("inner.x", "inners.x"))


@case
def nested_partial_true():
    return Outer().load({"inner": {"y": "a"}}, partial=True)


@case
def nested_none():
    return (Outer().load({"inner": None}), )


@case
def nested_dump():
    return Outer().dump(
        {
            "inner": {"x": 1, "y": "a"},
            "inners": [{"x": 1}],
            "only": {"x": 1, "y": 2},
            "excl": {"x": 1, "y": 2},
            "lst": [{"x": 1}],
            "by_name": None,
            "pl": {"x": 5},
            "pls": [{"x": 6}],
            "raw": {"q": 1},
        }
    )


class Tree(Schema):
    name = fields.Str()
    children = fields.List(fields.Nested(lambda: Tree()))


def _tree(d):
    t = {"name": "leaf"}
    for _ in range(d):
        t = {"name": "n", "children": [t]}
    return t


@case
def nested_tree_load_dump():
    t = _tree(30)
    return (Tree().load(t) == t, Tree().dump(t) == t)


@case
def nested_tree_too_deep():
    return Tree().load(_tree(5000))


# ----------------------------------------------------------------- containers


class OMap(fields.Mapping):
    mapping_type = collections.OrderedDict


class Cont(Schema):
    lst = fields.List(fields.Int())
    tup = fields.Tuple((fields.Int(), fields.Str()))
    dct = fields.Dict(keys=fields.Str(validate=validate.Length(max=2)), values=fields.Int())
    dct_plain = fields.Dict()
    dct_vals = fields.Dict(values=fields.Int())
    mp = OMap(keys=fields.Int())


@case
def containers_load_each():
    out = []
    s = Cont()
    cases = {
        "lst": [[1, "2"], [1, "x", 3], (1,), {1, 2}, "abc", {"a": 1}, 5, None, range(3)],
        "tup": [[1, "a"], (1, 2), [1], [1, "a", 3], "ab", ["x", 1]],
        "dct": [{"a": "1"}, {"abc": 1, "b": "x"}, [], {1: 2}],
        "dct_plain": [{"a": 1}, collections.OrderedDict(a=1), 5],
        "dct_vals": [{"a": "x", "b": "2"}],
        "mp": [{"1": "a", "x": "b"}],
    }
    for name, vals in cases.items():
        for v in vals:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def containers_dump_each():
    s = Cont()
    return [
        outcome(lambda: s.dump({"lst": [1, 2], "tup": (1, "a"), "dct": {"a": 1}, "dct_plain": {"z": 1}, "mp": {1: "x"}})),
        outcome(lambda: s.dump({"lst": None, "tup": None, "dct": None})),
        outcome(lambda: s.dump({"tup": (1,)})),
    ]


# ----------------------------------------------------------------- enum / method / function


class Color(enum.Enum):
    RED = 1
    GREEN = "g"


class Num(enum.Enum):
    ONE = 1
    TWO = 2


class EMF(Schema):
    e = fields.Enum(Color)
    ev = fields.Enum(Color, by_value=True)
    evi = fields.Enum(Num, by_value=fields.Int())
    m = fields.Method("get_m", "load_m")
    f = fields.Function(lambda o: o.get("x", 0) * 2, lambda v: v + 1)
    fo = fields.Function(lambda o, ctx=None: "only-serialize")

    def get_m(self, obj):
        return obj.get("x")

    def load_m(self, value):
        return {"loaded": value}


@case
def enum_method_function_load():
    s = EMF()
    out = []
    for name, vals in {"e": ["RED", "BLUE", 1, Color.GREEN], "ev": [1, "g", 3], "evi": ["1", "x"], "m": [5], "f": [1], "fo": [1]}.items():
        for v in vals:
            out.append((name, outcome(lambda: s.load({name: v}))))
    return out


@case
def enum_method_function_dump():
    return EMF().dump({"e": Color.RED, "ev": Color.GREEN, "evi": Num.TWO, "x": 4})


# ----------------------------------------------------------------- custom / overridden behaviour


class Upper(fields.Str):
    def _deserialize(self, value, attr, data, **kwargs):
        return super()._deserialize(value, attr, data, **kwargs).upper()

    def _serialize(self, value, attr, obj, **kwargs):
        return "<" + str(value) + ">"


class SubAttrOnly(fields.Int):
    default_error_messages = {"invalid": "custom invalid int"}


class DeserOverride(fields.Field):
    def deserialize(self, value, attr=None, data=None, **kwargs):
        return ("deser", value, attr, sorted(kwargs))


class MakeErr(fields.Int):
    def make_error(self, key, **kwargs):
        return ValidationError(f"custom-{key}")


class Customs(Schema):
    up = Upper()
    sub = SubAttrOnly()
    dov = DeserOverride()
    me = MakeErr(required=True)

    class Meta:
        dict_class = collections.OrderedDict


@case
def customs_load():
    return Customs().load({"up": "abc", "sub": "x", "dov": 5})


@case
def customs_load_partial():
    return Customs().load({"dov": 5}, partial=("x",))


@case
def customs_dump():
    return Customs().dump({"up": "abc", "sub": 3})


class GetAttr(Schema):
    a = fields.Int()
    b = fields.Int(attribute="b.c")

    def get_attribute(self, obj, attr, default):
        return {"a": 10, "b.c": 20}.get(attr, default)


@case
def get_attribute_override():
    return GetAttr().dump(object())


class HandleErr(Schema):
    a = fields.Int()

    def handle_error(self, error, data, *, many, **kwargs):
        raise ValueError(f"handled {error.messages} many={many} kw={sorted(kwargs)}")


@case
def handle_error_override():
    return HandleErr().load({"a": "x"})


@case
def handle_error_override_validate():
    return HandleErr().validate({"a": "x"})


class OverrideDeserialize(Schema):
    a = fields.Int()

    def _deserialize(self, data, **kw):
        r = super()._deserialize(data, **kw)
        r["over"] = True
        return r


@case
def schema_override_deserialize():
    return OverrideDeserialize().load({"a": 1})


class OverrideDoLoad(Schema):
    a = fields.Int()

    def _do_load(self, data, **kw):
        r = super()._do_load(data, **kw)
        return ("wrapped", r)


@case
def schema_override_do_load():
    s = OverrideDoLoad()
    return (s.load({"a": 1}), s.validate({"a": "x"}))


class ErrMsgs(Schema):
    a = fields.Int(error_messages={"invalid": "A {input} bad", "required": "need A"}, required=True)

    class Meta:
        pass

    error_messages = {"unknown": "who is this", "type": "wrong type"}


@case
def error_messages_custom():
    return (outcome(lambda: ErrMsgs().load({"a": "q", "zz": 1})), outcome(lambda: ErrMsgs().load({})), outcome(lambda: ErrMsgs().load(5)))


class BadErrKey(fields.Int):
    def _deserialize(self, value, attr, data, **kwargs):
        raise self.make_error("does_not_exist")


class BadKey(Schema):
    a = BadErrKey()


@case
def make_error_missing_key():
    return BadKey().load({"a": 1})


# ----------------------------------------------------------------- invalidation scenarios


@case
def invalidation_field_attr_change():
    s = Basic()
    r1 = outcome(lambda: s.load({}))
    s.fields["name"].required = False
    r2 = outcome(lambda: s.load({}))
    s.fields["id"].validators.append(validate.Range(max=0))
    r3 = outcome(lambda: s.load({"id": 5}))
    s.fields["id"].allow_none = True
    r4 = outcome(lambda: s.load({"id": None}))
    return [r1, r2, r3, r4]


@case
def invalidation_schema_attr_change():
    s = Basic()
    r1 = outcome(lambda: s.load({"name": "x", "q": 1}))
    s.unknown = INCLUDE
    r2 = outcome(lambda: s.load({"name": "x", "q": 1}))
    s.many = True
    r3 = outcome(lambda: s.load([{"name": "x"}]))
    s.error_messages = {"type": "TT", "unknown": "UU"}
    r4 = outcome(lambda: s.load([1]))
    return [r1, r2, r3, r4]


@case
def invalidation_class_monkeypatch():
    class S(Schema):
        a = fields.Int()

    s = S()
    r1 = outcome(lambda: s.load({"a": "1"}))
    orig = fields.Integer._validated
    fields.Integer._validated = lambda self, value: "patched"
    try:
        r2 = outcome(lambda: s.load({"a": "1"}))
    finally:
        fields.Integer._validated = orig
    r3 = outcome(lambda: s.load({"a": "1"}))
    S.get_attribute = lambda self, obj, attr, default: 99
    r4 = outcome(lambda: s.dump({"a": 1}))
    return [r1, r2, r3, r4]


@case
def invalidation_error_messages_mutation():
    s = Basic()
    r1 = outcome(lambda: s.load({"id": "x", "name": "n"}))
    s.fields["id"].error_messages["invalid"] = "changed {input}"
    r2 = outcome(lambda: s.load({"id": "x", "name": "n"}))
    return [r1, r2]


@case
def invalidation_instance_method_shadow():
    s = Basic()
    r1 = outcome(lambda: s.load({"name": "n"}))
    s.fields["name"].deserialize = lambda value, attr=None, data=None, **kw: "shadowed"
    r2 = outcome(lambda: s.load({"name": "n"}))
    return [r1, r2]


@case
def only_exclude_load_dump_only():
    class S(Schema):
        a = fields.Int()
        b = fields.Int(dump_only=True)
        c = fields.Int(load_only=True)
        d = fields.Int()

    s = S(only=("a", "b", "c"), exclude=("a",))
    return (outcome(lambda: s.load({"a": 1, "b": 2, "c": 3, "d": 4})), outcome(lambda: s.dump({"a": 1, "b": 2, "c": 3, "d": 4})))


@case
def context_with_method_field():
    from marshmallow.experimental.context import Context

    class S(Schema):
        a = fields.Method("m")

        def m(self, obj):
            return Context.get()["k"]

    with Context({"k": "ctx-value"}):
        return S().dump({})


@case
def from_dict_schema():
    S = Schema.from_dict({"a": fields.Int(), "b": fields.Str(data_key="B")})
    return (S().load({"a": "1", "B": "x"}), S().dump({"a": 1, "b": "y"}))


@case
def list_input_generator_and_set():
    s = Basic()
    return (outcome(lambda: s.load({"name": "n", "tags": (x for x in ["a", "b"])})), outcome(lambda: s.load({"name": "n", "tags": {"z"}})))


# ----------------------------------------------------------------- _hooks defaultdict key order
# The reference subscripts `self._hooks[TAG]` lazily; the inserted keys (and their order) are
# observable through `Schema._hooks`.


def _hook_classes():
    class Plain(Schema):
        a = fields.Int()

    class WithPre(Schema):
        a = fields.Int()

        @pre_load
        def p(self, data, **kw):
            if data.get("fail"):
                raise ValidationError("pre failed")
            return data

    class WithPostDump(Schema):
        a = fields.Int()

        @post_dump
        def p(self, data, **kw):
            return data

    return Plain, WithPre, WithPostDump


@case
def hooks_keys_after_load():
    out = []
    for cls in _hook_classes():
        cls().load({"a": 1})
        out.append(list(cls._hooks))
    return out


@case
def hooks_keys_after_validate():
    out = []
    for cls in _hook_classes():
        cls().validate({"a": 1})
        out.append(list(cls._hooks))
    return out


@case
def hooks_keys_after_failed_load():
    out = []
    for cls in _hook_classes():
        try:
            cls().load({"a": "x"})
        except ValidationError:
            pass
        out.append(list(cls._hooks))
    return out


@case
def hooks_keys_after_failed_pre_load():
    _, cls, _ = _hook_classes()
    try:
        cls().load({"fail": 1})
    except ValidationError:
        pass
    return list(cls._hooks)


@case
def hooks_keys_after_dump_then_load():
    out = []
    for cls in _hook_classes():
        cls().dump({"a": 1})
        out.append(list(cls._hooks))
        cls().load({"a": 1})
        out.append(list(cls._hooks))
    return out


@case
def hooks_keys_nested_load():
    class Inner(Schema):
        x = fields.Int()

    class Outer(Schema):
        i = fields.Nested(Inner)

    Outer().load({"i": {"x": 1}})
    return (list(Outer._hooks), list(Inner._hooks))


def main():
    out = {}
    for name, fn in CASES.items():
        out[name] = outcome(fn)
    json.dump(out, sys.stdout, indent=0, sort_keys=True)
    try:
        from marshmallow import _native, schema

        if schema._NATIVE:
            sys.stderr.write("NATIVE_STATS " + json.dumps(_native.stats()) + "\n")
    except ImportError:
        pass


if __name__ == "__main__":
    main()
