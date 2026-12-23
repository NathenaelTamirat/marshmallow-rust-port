"""Regression tests for the native engine (marshmallow._native).

Run: .venv/bin/python -m pytest -q python_tests_native
"""

import copy
import datetime as dt
import gc
import os
import subprocess
import sys
import threading
import uuid
import weakref

import pytest
from hypothesis import HealthCheck, given, settings
from hypothesis import strategies as st

from marshmallow import (
    EXCLUDE,
    Schema,
    ValidationError,
    fields,
    schema,
    validate,
)

try:  # absent where no extension was built (e.g. free-threaded 3.13): Python path only
    from marshmallow import _native
except ImportError:
    _native = None

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

pytestmark = pytest.mark.skipif(not schema._NATIVE, reason="native engine disabled")


def stats():
    return _native.stats()


def make_s():
    # A fresh class per test: Field.__deepcopy__ is shallow, so mutating a schema instance's
    # field validators list mutates the class-level declared field (as in the original).
    class S(Schema):
        a = fields.Int()
        b = fields.Str(required=True)
        c = fields.List(fields.Float())

    return S


def S(*args, **kwargs):
    return make_s()(*args, **kwargs)


# ----------------------------------------------------------------- differential vs original


def test_differential_against_reference_marshmallow():
    if not os.path.exists(os.path.join(ROOT, ".venv-ref", "bin", "python")):
        pytest.skip("reference venv not available")
    p = subprocess.run([sys.executable, os.path.join(HERE, "compare.py")], capture_output=True, text=True)
    assert p.returncode == 0, p.stdout + p.stderr
    assert "mismatches=0" in p.stdout


# ----------------------------------------------------------------- native path is used


def test_dump_load_validate_are_native():
    s = S()
    before = stats()
    assert s.dump({"a": 1, "b": "x", "c": [1]}) == {"a": 1, "b": "x", "c": [1.0]}
    assert s.load({"a": "1", "b": "x"}) == {"a": 1, "b": "x"}
    assert s.validate({"a": "q"}) == {"a": ["Not a valid integer."], "b": ["Missing data for required field."]}
    with pytest.raises(ValidationError) as ei:
        s.load({"a": "q", "b": "x", "c": [1, "z"]})
    assert ei.value.messages == {"a": ["Not a valid integer."], "c": {1: ["Not a valid number."]}}
    assert ei.value.valid_data == {"b": "x", "c": [1.0]}
    after = stats()
    assert after["native_dumps"] == before["native_dumps"] + 1
    assert after["native_loads"] == before["native_loads"] + 2
    assert after["native_validates"] == before["native_validates"] + 1
    assert after["python_fallback"] == before["python_fallback"]


def test_nested_is_native():
    class Inner(Schema):
        x = fields.Int()

    class Outer(Schema):
        inner = fields.Nested(Inner)
        inners = fields.List(fields.Nested(Inner))

    before = stats()
    assert Outer().load({"inner": {"x": "1"}, "inners": [{"x": 2}]}) == {"inner": {"x": 1}, "inners": [{"x": 2}]}
    assert stats()["native_nested"] == before["native_nested"] + 2


def test_custom_field_callbacks_counted():
    class Up(fields.Str):
        def _deserialize(self, value, attr, data, **kwargs):
            return value.upper()

    class X(Schema):
        u = Up()

    before = stats()
    assert X().load({"u": "ab"}) == {"u": "AB"}
    assert stats()["custom_field_calls"] == before["custom_field_calls"] + 1
    info = _native.plan_info(X())
    assert info["load_fields"]["u"]["_deserialize"] == "custom"
    assert info["load_fields"]["u"]["deserialize"] == "native"


def test_python_validator_callbacks_counted():
    class X(Schema):
        v = fields.Int(validate=[lambda v: None, validate.Range(min=0)])

    before = stats()
    X().load({"v": 1})
    assert stats()["python_validator_calls"] == before["python_validator_calls"] + 1
    assert _native.plan_info(X())["load_fields"]["v"]["validators"] == "1/2 native"


# ----------------------------------------------------------------- fallbacks


def test_overridden_orchestration_falls_back():
    class X(Schema):
        a = fields.Int()

        def _deserialize(self, data, **kw):
            r = super()._deserialize(data, **kw)
            r["seen"] = True
            return r

    before = stats()
    assert X().load({"a": "1"}) == {"a": 1, "seen": True}
    assert stats()["python_fallback"] > before["python_fallback"]
    info = _native.plan_info(X())
    assert info["load_native"] is False
    assert "_deserialize" in info["python_orchestration"]
    assert info["dump_native"] is True


def test_overridden_do_load_runs_python_validate():
    calls = []

    class X(Schema):
        a = fields.Int()

        def _do_load(self, data, **kw):
            calls.append(kw)
            return super()._do_load(data, **kw)

    assert X().validate({"a": "x"}) == {"a": ["Not a valid integer."]}
    assert calls and calls[0]["postprocess"] is False


def test_env_var_disables_native():
    code = "import marshmallow, marshmallow.schema as s; print(s._NATIVE)"
    env = dict(os.environ, MARSHMALLOW_NATIVE="0")
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env).stdout.strip()
    assert out == "False"
    env["MARSHMALLOW_NATIVE"] = "1"
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env).stdout.strip()
    assert out == "True"


# ----------------------------------------------------------------- plan invalidation


def test_plan_invalidated_on_field_change():
    s = S()
    s.load({"b": "x"})  # warm-up: the lazily inserted `_hooks` tags exist from here on
    with pytest.raises(ValidationError):
        s.load({})
    compiles = stats()["plan_compiles"]
    s.load({"b": "x"})
    assert stats()["plan_compiles"] == compiles  # cached
    s.fields["b"].required = False
    assert s.load({}) == {}
    assert stats()["plan_compiles"] == compiles + 1
    s.load({})
    assert stats()["plan_compiles"] == compiles + 1  # cached again


def test_plan_invalidated_on_validator_list_mutation():
    s = S()
    assert s.load({"a": 5, "b": "x"}) == {"a": 5, "b": "x"}
    s.fields["a"].validators.append(validate.Range(max=1))
    with pytest.raises(ValidationError) as ei:
        s.load({"a": 5, "b": "x"})
    assert ei.value.messages == {"a": ["Must be less than or equal to 1."]}


def test_plan_invalidated_on_class_monkeypatch():
    s = S()
    assert s.load({"a": "3", "b": "x"})["a"] == 3
    orig = fields.Integer._validated
    fields.Integer._validated = lambda self, value: -1
    try:
        assert s.load({"a": "3", "b": "x"})["a"] == -1
    finally:
        fields.Integer._validated = orig
    assert s.load({"a": "3", "b": "x"})["a"] == 3


def test_schema_attributes_read_dynamically():
    s = S()
    with pytest.raises(ValidationError):
        s.load({"b": "x", "zz": 1})
    s.unknown = EXCLUDE
    assert s.load({"b": "x", "zz": 1}) == {"b": "x"}
    s.many = True
    assert s.load([{"b": "x"}]) == [{"b": "x"}]


def test_copies_work():
    s = S()
    s.load({"b": "x"})
    for c in (copy.copy(s), copy.deepcopy(s)):
        assert c.load({"a": 1, "b": "y"}) == {"a": 1, "b": "y"}


# ----------------------------------------------------------------- resource safety


def test_schemas_are_garbage_collected_and_registry_bounded():
    class Node(Schema):
        a = fields.Int()
        n = fields.Nested(lambda: Node(), allow_none=True)

    s = Node()
    s.load({"a": 1, "n": {"a": 2}})
    r = weakref.ref(s)
    del s
    gc.collect()
    assert r() is None
    for _ in range(200):
        Node().load({"a": 1, "n": {"a": 2}})
    gc.collect()
    base = stats()["watched_dicts"]
    for _ in range(2000):
        Node().load({"a": 1, "n": {"a": 2}})
    gc.collect()
    assert stats()["watched_dicts"] <= base + 50


def test_deep_nesting_raises_recursion_error():
    class Tree(Schema):
        c = fields.Nested(lambda: Tree(), allow_none=True)

    data = None
    for _ in range(20000):
        data = {"c": data}
    with pytest.raises(RecursionError):
        Tree().load(data)


def test_deep_nesting_in_small_thread_stack_does_not_crash():
    class Tree(Schema):
        c = fields.Nested(lambda: Tree(), allow_none=True)

    data = None
    for _ in range(5000):
        data = {"c": data}
    result = []

    def run():
        try:
            Tree().load(data)
            result.append("ok")
        except RecursionError:
            result.append("recursion")

    old = threading.stack_size(1024 * 1024)
    try:
        t = threading.Thread(target=run)
        t.start()
        t.join()
    finally:
        threading.stack_size(old)
    assert result in (["ok"], ["recursion"])


def test_threads_produce_consistent_results():
    s = S(many=True)
    data = [{"a": str(i), "b": "x", "c": [i]} for i in range(200)]
    expected = s.load(data)
    errors = []

    def run():
        for _ in range(50):
            if s.load(data) != expected:
                errors.append(1)

    threads = [threading.Thread(target=run) for _ in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors


def test_user_exceptions_propagate_unchanged():
    class Boom(Exception):
        pass

    def bad(v):
        raise Boom("x")

    class X(Schema):
        a = fields.Int(validate=bad)

    with pytest.raises(Boom):
        X().load({"a": 1})


# ----------------------------------------------------------------- leaf fuzzing vs Python code paths
# `field.deserialize(...)` called directly runs the original Python implementation; `Schema.load`
# runs the native engine. Both must agree exactly (value, type, or error message).


def _py(field, v):
    try:
        r = field.deserialize(v)
        return ("ok", type(r).__name__, repr(r))
    except ValidationError as e:
        return ("err", e.messages)


def _native_load(sch, v):
    try:
        r = sch.load({"f": v})["f"]
        return ("ok", type(r).__name__, repr(r))
    except ValidationError as e:
        return ("err", e.messages["f"])


def _make(field):
    return Schema.from_dict({"f": field})()


FUZZ = settings(max_examples=int(os.environ.get("NATIVE_FUZZ_EXAMPLES", "400")), deadline=None, suppress_health_check=list(HealthCheck))

iso_like = st.from_regex(
    r"\A[0-9]{1,5}-?[0-9]{1,2}-?[0-9]{1,2}([T ][0-9]{1,2}(:?[0-9]{2}(:?[0-9]{2}([.,][0-9]{0,8})?)?)?)?(Z|[+-][0-9]{2}(:?[0-9]{2}(:?[0-9]{2}(\.[0-9]{1,6})?)?)?)?\Z"
)


@pytest.mark.parametrize("field_cls", [fields.DateTime, fields.NaiveDateTime, fields.AwareDateTime])
@FUZZ
@given(v=st.one_of(iso_like, st.text(max_size=30), st.datetimes().map(dt.datetime.isoformat)))
def test_fuzz_datetime_iso(field_cls, v):
    f = field_cls()
    assert _native_load(_make(field_cls()), v) == _py(f, v)


@FUZZ
@given(v=st.one_of(st.from_regex(r"\A[0-9]{1,2}(:?[0-9]{2}(:?[0-9]{2}([.,][0-9]{0,8})?)?)?(Z|[+-][0-9]{2}(:?[0-9]{2})?)?\Z"), st.times().map(dt.time.isoformat)))
def test_fuzz_time_iso(v):
    assert _native_load(_make(fields.Time()), v) == _py(fields.Time(), v)


@FUZZ
@given(v=st.one_of(st.from_regex(r"\A[0-9]{4}-?(W?[0-9]{2}-?[0-9]{1,2}|[0-9]{3})\Z"), st.dates().map(dt.date.isoformat), st.text(max_size=12)))
def test_fuzz_date_iso(v):
    assert _native_load(_make(fields.Date()), v) == _py(fields.Date(), v)


@FUZZ
@given(v=st.one_of(st.floats(allow_nan=True), st.integers(min_value=-10, max_value=10**12), st.text(max_size=12)))
@pytest.mark.parametrize("fmt", ["timestamp", "timestamp_ms"])
def test_fuzz_timestamps(fmt, v):
    assert _native_load(_make(fields.DateTime(format=fmt)), v) == _py(fields.DateTime(format=fmt), v)


@FUZZ
@given(d=st.datetimes(timezones=st.one_of(st.none(), st.timedeltas(min_value=dt.timedelta(hours=-23), max_value=dt.timedelta(hours=23)).map(dt.timezone))))
@pytest.mark.parametrize("fmt", ["iso", "rfc", "timestamp", "timestamp_ms", "%Y-%m-%dT%H:%M:%S.%f%z %j %U %w"])
def test_fuzz_datetime_dump(fmt, d):
    f = fields.DateTime(format=fmt)
    sch = _make(fields.DateTime(format=fmt))
    try:
        expected = ("ok", f._serialize(d, "f", None))
    except Exception as e:  # noqa: BLE001
        expected = ("exc", type(e).__name__)
    try:
        got = ("ok", sch.dump({"f": d})["f"])
    except Exception as e:  # noqa: BLE001
        got = ("exc", type(e).__name__)
    assert got == expected


@FUZZ
@given(v=st.one_of(st.text(max_size=40), st.uuids().map(str), st.uuids().map(lambda u: u.hex.upper()), st.uuids().map(lambda u: "{%s}" % u), st.uuids().map(lambda u: u.urn)))
def test_fuzz_uuid(v):
    assert _native_load(_make(fields.UUID()), v) == _py(fields.UUID(), v)


ip_like = st.one_of(
    st.ip_addresses().map(str),
    st.ip_addresses().map(lambda a: a.exploded),
    st.from_regex(r"\A[0-9]{1,4}(\.[0-9]{1,4}){0,4}\Z"),
    st.from_regex(r"\A[0-9a-fA-F:]{0,41}(%[a-z0-9]{0,4})?\Z"),
    st.text(max_size=20),
)


@pytest.mark.parametrize("field_cls", [fields.IP, fields.IPv4, fields.IPv6])
@FUZZ
@given(v=ip_like)
def test_fuzz_ip(field_cls, v):
    assert _native_load(_make(field_cls()), v) == _py(field_cls(), v)


url_like = st.one_of(
    st.from_regex(r"\A(https?|ftps?|[a-z]{1,5})://([a-z0-9-]{0,10}\.){0,3}[a-z0-9-]{0,10}(\.[a-z]{0,6})?(:[0-9]{0,6})?(/[a-zA-Z0-9_.~%-]{0,8}){0,3}(\?[a-z=&]{0,10})?(#[a-z]{0,5})?\Z"),
    st.from_regex(r"\Ahttps?://\[[0-9a-f:]{2,20}\](:[0-9]{1,5})?/?\Z"),
    st.from_regex(r"\Ahttps?://[0-9]{1,3}(\.[0-9]{1,3}){3}(:[0-9]{1,5})?/?\Z"),
    st.text(max_size=30),
)


@pytest.mark.parametrize(
    "kw",
    [{}, {"relative": True}, {"require_tld": False}, {"relative": True, "absolute": False}, {"schemes": {"ftp"}}],
    ids=["default", "relative", "no_tld", "relative_only", "ftp"],
)
@FUZZ
@given(v=url_like)
def test_fuzz_url_validator(kw, v):
    assert _native_load(_make(fields.Url(**kw)), v) == _py(fields.Url(**kw), v)


email_like = st.one_of(
    st.emails(),
    st.from_regex(r"\A[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~\"-]{0,12}@([a-z0-9-]{0,10}\.){0,3}[a-z0-9-]{0,10}\Z"),
    st.from_regex(r"\A[a-z]{1,5}@\[[0-9.:a-fA-FIPv]{1,20}\]\Z"),
    st.text(max_size=30),
)


@FUZZ
@given(v=email_like)
def test_fuzz_email_validator(v):
    assert _native_load(_make(fields.Email()), v) == _py(fields.Email(), v)


@FUZZ
@given(v=st.one_of(st.integers(), st.floats(allow_nan=True), st.text(max_size=12), st.booleans(), st.decimals(allow_nan=True)))
@pytest.mark.parametrize(
    "field_factory",
    [fields.Int, lambda: fields.Int(strict=True), fields.Float, lambda: fields.Float(allow_nan=True), fields.Decimal, lambda: fields.Decimal(places=2, allow_nan=True)],
    ids=["int", "int_strict", "float", "float_nan", "decimal", "decimal_places"],
)
def test_fuzz_numbers(field_factory, v):
    assert _native_load(_make(field_factory()), v) == _py(field_factory(), v)


@FUZZ
@given(v=st.one_of(st.integers(min_value=-(10**6), max_value=10**6), st.floats(allow_nan=True, allow_infinity=True), st.text(max_size=8)))
@pytest.mark.parametrize("precision", ["days", "seconds", "microseconds", "milliseconds", "minutes", "hours", "weeks"])
def test_fuzz_timedelta(precision, v):
    assert _native_load(_make(fields.TimeDelta(precision=precision)), v) == _py(fields.TimeDelta(precision=precision), v)


@FUZZ
@given(v=st.timedeltas())
@pytest.mark.parametrize("precision", ["days", "seconds", "microseconds", "milliseconds", "minutes", "hours", "weeks"])
def test_fuzz_timedelta_dump(precision, v):
    f = fields.TimeDelta(precision=precision)
    assert _make(fields.TimeDelta(precision=precision)).dump({"f": v})["f"] == f._serialize(v, "f", None)


@FUZZ
@given(u=st.uuids())
def test_fuzz_uuid_dump(u):
    assert _make(fields.UUID()).dump({"f": u})["f"] == str(u)


def test_plan_info_shape():
    info = _native.plan_info(S())
    assert info["dump_native"] and info["load_native"] and info["validate_native"]
    assert set(info["load_fields"]) == {"a", "b", "c"}
    assert info["load_fields"]["c"]["_deserialize"] == "list"


def test_reset_stats():
    S().load({"b": "x"})
    _native.reset_stats()
    assert stats()["native_loads"] == 0


def test_uuid_results_are_real_uuid_objects():
    r = Schema.from_dict({"u": fields.UUID()})().load({"u": "12345678-1234-5678-1234-567812345678"})["u"]
    assert type(r) is uuid.UUID
    assert r.is_safe is uuid.SafeUUID.unknown
    assert r == uuid.UUID("12345678-1234-5678-1234-567812345678")
    assert hash(r) == hash(uuid.UUID("12345678-1234-5678-1234-567812345678"))


rfc_like = st.one_of(
    st.datetimes(timezones=st.one_of(st.none(), st.timedeltas(min_value=dt.timedelta(hours=-23), max_value=dt.timedelta(hours=23)).map(dt.timezone))).map(
        lambda d: __import__("email.utils").utils.format_datetime(d)
    ),
    st.from_regex(r"\A((Mon|Tue|Wed|Thu|Fri|Sat|Sun), )?[0-9]{1,2} (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [0-9]{2,4} [0-9]{1,2}:[0-9]{2}(:[0-9]{2})? ([+-][0-9]{4}|GMT|UT|EST|PDT|[A-Z])?\Z"),
    st.text(max_size=30),
)


@FUZZ
@given(v=rfc_like)
def test_fuzz_rfc_parse(v):
    assert _native_load(_make(fields.DateTime(format="rfc")), v) == _py(fields.DateTime(format="rfc"), v)


@FUZZ
@given(
    d=st.datetimes(min_value=dt.datetime(1000, 1, 1)),
    fmt=st.sampled_from(["%Y-%m-%d %H:%M:%S", "%d/%m/%Y", "%Y%m%dT%H%M%S.%f", "%j %Y %H", "%Y-%m-%dT%H:%M:%S%z", "%y %m %d %I %p", "%b %d %Y", "%G-W%V-%u"]),
    tz=st.one_of(st.none(), st.timedeltas(min_value=dt.timedelta(hours=-23), max_value=dt.timedelta(hours=23)).map(dt.timezone)),
)
@pytest.mark.parametrize("field_cls", [fields.DateTime, fields.Date, fields.Time])
def test_fuzz_strptime_roundtrip(field_cls, d, fmt, tz):
    text = d.replace(tzinfo=tz).strftime(fmt)
    for v in (text, text + "x", text[:-1]):
        assert _native_load(_make(field_cls(format=fmt)), v) == _py(field_cls(format=fmt), v)


@FUZZ
@given(v=st.one_of(st.dates(), st.times(), st.times(timezones=st.timedeltas(min_value=dt.timedelta(hours=-23), max_value=dt.timedelta(hours=23)).map(dt.timezone))))
def test_fuzz_date_time_dump(v):
    field_cls = fields.Date if isinstance(v, dt.date) else fields.Time
    assert _make(field_cls()).dump({"f": v})["f"] == field_cls()._serialize(v, "f", None)


@pytest.mark.parametrize(
    "fmt,value",
    [
        ("%Y %Z", "2020 UTC"),
        ("%Y %Z", "2020 XYZ"),
        ("%d %d", "01 02"),
        ("%c", "Thu Jan  2 03:04:05 2020"),
        ("%x %X", "01/02/20 03:04:05"),
        ("%Y-%m-%d %%", "2020-01-02 %"),
        ("%s", "1577934245"),
        ("%Y %f", "2020 1234567"),
    ],
)
def test_strptime_unsupported_directives_fall_back(fmt, value):
    def guard(fn, *a):
        try:
            return fn(*a)
        except Exception as e:  # noqa: BLE001  (e.g. re.error for "%d %d", as CPython)
            return ("exc", type(e).__name__, str(e))

    for field_cls in (fields.DateTime, fields.Date, fields.Time):
        assert guard(_native_load, _make(field_cls(format=fmt)), value) == guard(_py, field_cls(format=fmt), value)


@pytest.mark.parametrize("fmt", ["%c", "%x", "%X", "%Z %z", "%Y", "%C %G %F", "%s", "%Q unknown", "100%"])
@pytest.mark.parametrize(
    "d",
    [dt.datetime(5, 1, 2, 3, 4, 5), dt.datetime(2020, 1, 2, 3, 4, 5, 6), dt.datetime(2020, 1, 2, tzinfo=dt.timezone(dt.timedelta(hours=2), "CEST"))],
)
def test_strftime_formats_match(fmt, d):
    f = fields.DateTime(format=fmt)
    try:
        expected = ("ok", f._serialize(d, "f", None))
    except Exception as e:  # noqa: BLE001
        expected = ("exc", type(e).__name__)
    try:
        got = ("ok", _make(fields.DateTime(format=fmt)).dump({"f": d})["f"])
    except Exception as e:  # noqa: BLE001
        got = ("exc", type(e).__name__)
    assert got == expected
