"""Self-tests: prove that the harness (a) passes identical behaviour and (b) DETECTS
deliberate differences of every kind it claims to compare.

Each negative test injects a difference -- either directly in the scenario (keyed on
``m.name``) or by monkeypatching the *port* package -- and asserts that
``harness.compare`` reports a mismatch mentioning the right thing.
"""

from __future__ import annotations

import collections
import datetime as dt
import decimal
import sys
import zoneinfo

import pytest

import harness


def _must_differ(fn, *needles, **kw):
    cmp = harness.compare(fn, **kw)
    assert not cmp.equal, "harness FAILED to detect an injected difference"
    rep = cmp.report(fn.__name__)
    for n in needles:
        assert n in rep, f"report does not mention {n!r}:\n{rep}"
    return rep


def test_ref_and_port_are_distinct_packages():
    port = harness.port_module()
    ref = harness.ref_module()
    assert port is not ref
    assert port.__name__ == "marshmallow" and ref.__name__ == "marshmallow_ref"
    assert port.Schema is not ref.Schema
    assert port.ValidationError is not ref.ValidationError
    assert "difftest/_ref/marshmallow_ref" in ref.__file__.replace("\\", "/")
    # the port is either the source tree (python/marshmallow, maturin develop) or an
    # installed wheel (site-packages/marshmallow); never the reference copy
    port_file = port.__file__.replace("\\", "/")
    assert port_file.endswith("/marshmallow/__init__.py"), port_file
    assert "/python/marshmallow/" in port_file or "-packages/marshmallow/" in port_file, port_file
    assert "_ref" not in port_file, port_file
    # separate registries & sentinels
    assert port.class_registry._registry is not ref.class_registry._registry
    assert port.missing is not ref.missing


def test_identical_behaviour_passes():
    def sc(m):
        class S(m.Schema):
            a = m.fields.Int(required=True)
            b = m.fields.Str()

        s = S()
        m.rec("x")
        return [s.dump({"a": 1, "b": "x"}), m.capture(s.load, {"b": 1}), m.missing]

    cmp = harness.assert_same(sc)
    assert cmp.equal
    # canonical form maps the two ValidationError classes onto the same name
    assert "marshmallow.exceptions.ValidationError" in repr(cmp.ref_canon)
    assert "marshmallow_ref" not in repr(cmp.ref_canon)


def test_detects_value_difference():
    def sc(m):
        return {"a": 1 if m.name == "ref" else 2}

    _must_differ(sc, "[a]")


def test_detects_key_order_difference():
    def sc(m):
        return {"a": 1, "b": 2} if m.name == "ref" else {"b": 2, "a": 1}

    _must_differ(sc, "key ORDER differs")


def test_detects_bool_vs_int():
    _must_differ(lambda m: [1 if m.name == "ref" else True], "bool")


def test_detects_int_vs_float():
    _must_differ(lambda m: 1 if m.name == "ref" else 1.0, "float")


def test_detects_float_bits_and_nan():
    _must_differ(lambda m: 0.0 if m.name == "ref" else -0.0)
    _must_differ(lambda m: float("nan") if m.name == "ref" else -float("nan"))
    # identical nan passes
    harness.assert_same(lambda m: float("nan"))


def test_detects_decimal_exponent():
    _must_differ(lambda m: decimal.Decimal("1.0") if m.name == "ref" else decimal.Decimal("1.00"), "Decimal")


def test_detects_tz_class():
    def sc(m):
        tz = dt.UTC if m.name == "ref" else zoneinfo.ZoneInfo("UTC")
        return dt.datetime(2020, 1, 1, tzinfo=tz)

    _must_differ(sc, "tz")


def test_detects_dict_class():
    _must_differ(lambda m: {} if m.name == "ref" else collections.OrderedDict(), "OrderedDict")


def test_detects_exception_type_and_args():
    def sc(m):
        raise (ValueError if m.name == "ref" else TypeError)("boom")

    _must_differ(sc, "ValueError", "TypeError")

    def sc2(m):
        raise ValueError("a" if m.name == "ref" else "b")

    _must_differ(sc2, "args")


def test_detects_exception_vs_return():
    def sc(m):
        if m.name == "port":
            raise ValueError("x")
        return 1

    _must_differ(sc, "kind")


def test_detects_validation_error_fields():
    def sc(m):
        raise m.ValidationError({"a": ["x"]}, valid_data={"b": 1 if m.name == "ref" else 2})

    _must_differ(sc, "valid_data")

    def sc2(m):
        raise m.ValidationError("x", field_name="a" if m.name == "ref" else "b")

    _must_differ(sc2, "field_name")

    def sc3(m):
        raise m.ValidationError("x", **({"extra": 1} if m.name == "ref" else {}))

    _must_differ(sc3, "kwargs")


def test_detects_cause_difference():
    def sc(m):
        try:
            raise KeyError("k")
        except KeyError as e:
            if m.name == "ref":
                raise m.ValidationError("x") from e
            raise m.ValidationError("x") from None

    _must_differ(sc, "cause")


def test_detects_log_difference():
    def sc(m):
        m.rec("a")
        m.rec("b" if m.name == "ref" else "c")

    _must_differ(sc, "$log")


def test_detects_sentinel_vs_none():
    _must_differ(lambda m: m.missing if m.name == "ref" else None, "missing")


def test_detects_native_type_module():
    """A port object whose class lives in another module is reported."""

    class FakeVE(Exception):
        pass

    FakeVE.__module__ = "marshmallow._native"
    FakeVE.__qualname__ = "ValidationError"

    def sc(m):
        if m.name == "port":
            raise FakeVE("x")
        raise m.ValidationError("x")

    _must_differ(sc, "marshmallow._native")


# ---------------------------------------------------------------- monkeypatched port


def test_detects_monkeypatched_port_field(monkeypatch):
    import marshmallow.fields as pf

    orig = pf.Integer._validated

    def bad(self, value):
        return orig(self, value) + 1

    monkeypatch.setattr(pf.Integer, "_validated", bad)

    def sc(m):
        class S(m.Schema):
            n = m.fields.Integer()

        return S().load({"n": "41"})

    _must_differ(sc, "[n]")


def test_detects_monkeypatched_port_validator(monkeypatch):
    import marshmallow.validate as pv

    monkeypatch.setattr(pv.Range, "__call__", lambda self, value: value)

    def sc(m):
        class S(m.Schema):
            n = m.fields.Integer(validate=m.validate.Range(min=10))

        return m.capture(S().load, {"n": 1})

    _must_differ(sc, "kind")


def test_detects_monkeypatched_port_error_message(monkeypatch):
    import marshmallow.fields as pf

    monkeypatch.setitem(pf.Field.default_error_messages, "required", "Required!")

    def sc(m):
        class S(m.Schema):
            n = m.fields.Integer(required=True)

        return m.capture(S().load, {})

    _must_differ(sc, "messages")


def test_detects_monkeypatched_port_key_order(monkeypatch):
    import marshmallow.schema as ps

    orig = ps.Schema.dump

    def rev(self, obj, *, many=None):
        res = orig(self, obj, many=many)
        return dict(reversed(list(res.items()))) if isinstance(res, dict) else res

    monkeypatch.setattr(ps.Schema, "dump", rev)

    def sc(m):
        class S(m.Schema):
            a = m.fields.Int()
            b = m.fields.Int()

        return S().dump({"a": 1, "b": 2})

    _must_differ(sc, "key ORDER differs")


def test_isolated_runner_detects_port_crash():
    with pytest.raises(harness.Mismatch, match="crash"):
        harness.compare_isolated("test_selftest", "_crash_in_port")


def _crash_in_port(m):
    if m.name == "port":
        import os

        os._exit(139)
    return 1


def _frame_limited(m, port_value):
    """ref: RecursionError under the normal frame limit, 1 when unbounded; port: port_value."""
    import sys

    def op():
        if m.name == "port":
            if port_value == "recursion":
                raise RecursionError("maximum recursion depth exceeded")
            return port_value
        if sys.getrecursionlimit() < 100_000:
            raise RecursionError("maximum recursion depth exceeded")
        return 1

    return [m.capture(op)]


def _deep_port_right(m):
    return _frame_limited(m, 1)


def _deep_port_wrong(m):
    return _frame_limited(m, 2)


def _port_recursion_where_ref_ok(m):
    def op():
        if m.name == "port":
            raise RecursionError("maximum recursion depth exceeded")
        return 1

    return [m.capture(op)]


def test_deeper_than_reference_accepts_only_ground_truth():
    _, accepted = harness.compare_isolated("test_selftest", "_deep_port_right", deeper_than_reference_ok=True)
    assert accepted == ["test_selftest._deep_port_right[0] (checked against reference with frame limit lifted)"]


def test_deeper_than_reference_rejects_wrong_value():
    with pytest.raises(harness.Mismatch):
        harness.compare_isolated("test_selftest", "_deep_port_wrong", deeper_than_reference_ok=True)


def test_deeper_than_reference_rejects_port_recursion_error():
    with pytest.raises(harness.Mismatch):
        harness.compare_isolated("test_selftest", "_port_recursion_where_ref_ok", deeper_than_reference_ok=True)


def test_deeper_than_reference_off_by_default():
    with pytest.raises(harness.Mismatch):
        harness.compare_isolated("test_selftest", "_deep_port_right")


def test_isolated_runner_passes_identical():
    harness.compare_isolated("test_selftest", "_identical")


def _identical(m):
    class S(m.Schema):
        a = m.fields.Int()

    return S().dump({"a": 1})


def test_canon_handles_cycles_and_depth():
    a = []
    a.append(a)
    assert harness.canon(a)  # no infinite recursion
    deep = cur = {}
    for _ in range(5000):
        cur["x"] = {}
        cur = cur["x"]
    assert harness.canon(deep)
    assert sys.getrecursionlimit() < 200_000  # restored


# ---------------------------------------------------------------- unknown-key order relaxation


def _schema_with_known(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int(data_key="B")

    # binds fields -> a, b, B are field keys; u1..u3 are input keys -> eligible
    S().load({"u1": 1, "u2": 2, "u3": 3, "a": 1, "B": 2}, unknown=m.EXCLUDE)
    return S


@pytest.mark.skipif(harness._STRICT_ORDER, reason="DIFFTEST_STRICT_ORDER=1 disables the relaxation under test")
def test_relaxation_accepts_reordered_unknown_keys():
    def sc(m):
        _schema_with_known(m)
        msg = ["Unknown field."]
        if m.name == "ref":
            return {"a": 1, "u1": msg, "u2": msg, "u3": msg, "_schema": ["x"]}
        return {"a": 1, "u3": msg, "u1": msg, "u2": msg, "_schema": ["x"]}

    harness.assert_same(sc)


def test_relaxation_rejects_reordered_known_keys():
    def sc(m):
        _schema_with_known(m)
        return {"a": 1, "B": 2, "u": 3} if m.name == "ref" else {"B": 2, "a": 1, "u": 3}

    _must_differ(sc, "key ORDER differs")


def test_relaxation_rejects_moved_unknown_key():
    def sc(m):
        _schema_with_known(m)
        if m.name == "ref":
            return {"a": 1, "u1": 0, "u2": 0, "B": 2}
        return {"u1": 0, "a": 1, "u2": 0, "B": 2}

    _must_differ(sc, "key ORDER differs")


def test_relaxation_rejects_value_difference_under_reorder():
    def sc(m):
        _schema_with_known(m)
        if m.name == "ref":
            return {"u1": 1, "u2": 2}
        return {"u2": 2, "u1": 99}

    _must_differ(sc, "[u1]")


def test_relaxation_not_applied_to_keys_not_in_input():
    """Keys never seen in load() input are never eligible (e.g. dump output keys)."""
    _must_differ(lambda m: {"p": 0, "q": 0} if m.name == "ref" else {"q": 0, "p": 0}, "key ORDER")
    _must_differ(lambda m: {1: 0, 2: 0} if m.name == "ref" else {2: 0, 1: 0}, "key ORDER")


def test_known_keys_recorded_from_reference_only():
    def sc(m):
        class S(m.Schema):
            x = m.fields.Int(data_key="X", attribute="p.q")

        S()
        return 1

    cmp = harness.compare(sc)
    assert cmp.known == frozenset()  # nothing loaded -> nothing eligible

    def sc2(m):
        class S(m.Schema):
            x = m.fields.Int(data_key="X", attribute="p.q")

        S().load({"X": 1, "p": 2, "zz": 3}, unknown=m.EXCLUDE)
        return 1

    assert harness.compare(sc2).known == frozenset({"zz"})
    # the reference class is restored after the run
    ref = harness.ref_module()
    assert ref.Schema._bind_field.__qualname__ == "Schema._bind_field"
    assert ref.Schema._deserialize.__qualname__ == "Schema._deserialize"


# ---------------------------------------------------------------- property tests + regression capture


def test_property_test_detects_and_saves_regression(monkeypatch, tmp_path):
    """Inject a port bug; the Hypothesis leaf test must fail, shrink, and persist a
    replayable regression case which then fails on replay (and passes once fixed)."""
    unavailable = None
    try:
        import hypothesis.strategies  # noqa: F401
    except ImportError as exc:  # e.g. CPython 3.15.0a7, where Hypothesis cannot be imported
        unavailable = repr(exc)
    if unavailable:
        # skip outside the except block: on 3.15.0a7, formatting an exception whose
        # __context__ is this ImportError re-imports Hypothesis and crashes pytest's reporting
        pytest.skip(f"Hypothesis not importable: {unavailable}")
    import codec
    import marshmallow.fields as pf
    import test_property

    monkeypatch.setattr(codec, "REGRESSIONS", tmp_path)
    orig = pf.String._deserialize

    def bad(self, value, attr, data, **kwargs):
        res = orig(self, value, attr, data, **kwargs)
        return res + "!" if res else res

    monkeypatch.setattr(pf.String, "_deserialize", bad)
    with pytest.raises(harness.Mismatch):
        test_property.test_leaf_fields()
    files = list(tmp_path.glob("field-*.json"))
    assert len(files) == 1, files
    cases = codec.load_regressions()
    (name, kind, case), = cases
    assert kind == "field"
    with pytest.raises(harness.Mismatch):
        test_property.check_case(kind, case)
    monkeypatch.setattr(pf.String, "_deserialize", orig)
    test_property.check_case(kind, case)  # fixed -> passes


def test_every_scenario_function_is_collected():
    """Guard against sc_* functions defined after ``harness.collect(globals())``."""
    import importlib
    from pathlib import Path

    try:
        import hypothesis.strategies  # noqa: F401

        needs_hypothesis = set()
    except ImportError:  # these modules cannot be imported (see conftest.py)
        needs_hypothesis = {"test_property", "test_regressions"}
    for path in sorted(Path(__file__).parent.glob("test_*.py")):
        if path.stem in needs_hypothesis:
            continue
        mod = importlib.import_module(path.stem)
        defined = {k for k, v in vars(mod).items() if k.startswith("sc_") and callable(v)}
        if not defined:
            continue
        test = getattr(mod, "test_scenario", None)
        assert test is not None, f"{path.name}: sc_* functions but no test_scenario"
        collected = set()
        for mark in getattr(test, "pytestmark", []):
            if mark.name == "parametrize":
                collected |= {f.__name__ for f in mark.args[1]}
        assert defined == collected, f"{path.name}: not collected: {sorted(defined - collected)}"


# --- oracle fallback (reference capped even with the frame limit lifted) --------------


def _always_capped(m, port_value):
    def op():
        if m.name == "port":
            return port_value
        raise RecursionError("maximum recursion depth exceeded in comparison")

    return [m.capture(op)]


def _capped_port_right(m):
    return _always_capped(m, 1)


def _capped_port_right_oracle(m):
    return [1]


def _capped_port_wrong(m):
    return _always_capped(m, 2)


def _capped_port_wrong_oracle(m):
    return [1]


def _capped_no_oracle(m):
    return _always_capped(m, 1)


def test_oracle_accepts_matching_value():
    _, accepted = harness.compare_isolated("test_selftest", "_capped_port_right", deeper_than_reference_ok=True)
    assert accepted == ["test_selftest._capped_port_right[0] (checked against iterative oracle)"]


def test_oracle_rejects_wrong_value():
    with pytest.raises(harness.Mismatch):
        harness.compare_isolated("test_selftest", "_capped_port_wrong", deeper_than_reference_ok=True)


def test_no_oracle_means_mismatch():
    with pytest.raises(harness.Mismatch):
        harness.compare_isolated("test_selftest", "_capped_no_oracle", deeper_than_reference_ok=True)


def test_detects_missing_implicit_exception_context():
    def sc(m):
        def op():
            if m.name == "ref":
                try:
                    int("x")
                except ValueError:
                    raise KeyError("k")  # noqa: B904 -- implicit __context__ = ValueError
            raise KeyError("k")

        return m.capture(op)

    _must_differ(sc, "context")


def test_detects_different_explicit_cause():
    def sc(m):
        def op():
            try:
                int("x")
            except ValueError as e:
                if m.name == "ref":
                    raise KeyError("k") from e
                raise KeyError("k") from None

        return m.capture(op)

    _must_differ(sc, "cause")
