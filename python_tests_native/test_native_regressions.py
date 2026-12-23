"""Regression tests for parity/robustness fixes of the native engine.

Each scenario runs once with the native engine and once with the pure-Python implementation
(``schema._NATIVE`` toggled in-process, which is exactly what ``MARSHMALLOW_NATIVE=0`` selects)
and the observable results must be identical.

Run: .venv/bin/python -m pytest -q python_tests_native
"""

import copy
import gc
import os
import pickle
import subprocess
import sys
import weakref

import pytest

from marshmallow import (
    Schema,
    ValidationError,
    fields,
    post_load,
    pre_dump,
    pre_load,
    schema,
)

try:  # absent where no extension was built (e.g. free-threaded 3.13): Python path only
    from marshmallow import _native
except ImportError:
    _native = None

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

native_only = pytest.mark.skipif(not schema._NATIVE, reason="native engine not active")


def both(fn):
    """Run ``fn()`` with the native engine and with the Python implementation."""
    assert schema._NATIVE
    out = []
    for native in (True, False):
        schema._NATIVE = native
        try:
            try:
                out.append(("ok", fn()))
            except Exception as exc:  # noqa: BLE001
                out.append(("raise", type(exc), getattr(exc, "messages", exc.args)))
        finally:
            schema._NATIVE = True
    return out


def assert_same(fn):
    native, python = both(fn)
    assert native == python
    return native


# ----------------------------------------------------------------- loader / availability


def _run(code, env=None):
    e = dict(os.environ)
    e["MARSHMALLOW_NATIVE"] = "1"
    e.update(env or {})
    r = subprocess.run(
        [sys.executable, "-c", code], cwd=ROOT, env=e, capture_output=True, text=True, check=False
    )
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


def test_package_works_when_native_import_fails():
    out = _run(
        "import sys; sys.modules['marshmallow._native'] = None\n"
        "import marshmallow as m\n"
        "class S(m.Schema):\n    a = m.fields.Int()\n"
        "print(m.schema._NATIVE, S().load({'a': '1'}), bool(m.schema._NATIVE_UNAVAILABLE_REASON))"
    )
    assert out == "False {'a': 1} True"


def test_package_works_when_native_init_fails():
    out = _run(
        "import sys, types\n"
        "fake = types.ModuleType('marshmallow._native'); fake.AVAILABLE = True\n"
        "def _init(mods): raise RuntimeError('boom')\n"
        "fake._init = _init; sys.modules['marshmallow._native'] = fake\n"
        "import marshmallow as m\n"
        "print(m.schema._NATIVE, m.schema._NATIVE_UNAVAILABLE_REASON)"
    )
    assert out.startswith("False marshmallow._native failed to initialise: RuntimeError('boom')")


def test_native_disabled_by_env():
    out = _run(
        "import marshmallow as m; print(m.schema._NATIVE, m.schema._NATIVE_UNAVAILABLE_REASON)",
        env={"MARSHMALLOW_NATIVE": "0"},
    )
    assert out == "False disabled by MARSHMALLOW_NATIVE=0"


def test_availability_flags_consistent():
    if _native is None:
        assert not schema._NATIVE
        assert schema._NATIVE_UNAVAILABLE_REASON
    elif _native.AVAILABLE:
        assert _native.UNAVAILABLE_REASON is None
    else:
        assert isinstance(_native.UNAVAILABLE_REASON, str)
        assert not schema._NATIVE
        assert not hasattr(_native, "stats")


# ----------------------------------------------------------------- memory: plans must not leak


@native_only
def test_schema_classes_and_instances_are_collected():
    refs = []
    meta = type("Meta", (), {"register": False})  # the class registry would keep classes alive
    for i in range(300):

        class Inner(Schema):
            x = fields.Int()
            Meta = meta

        S = type(f"Leak{i}", (Schema,), {"a": fields.Int(), "n": fields.Nested(Inner), "Meta": meta})
        s = S()
        s.dump({"a": 1, "n": {"x": 2}})
        s.load({"a": 1, "n": {"x": 2}})
        refs.append((weakref.ref(S), weakref.ref(s), weakref.ref(Inner)))
        del S, s, Inner
    gc.collect()
    alive = [r for r in refs if any(w() is not None for w in r)]
    assert alive == []
    assert _native.stats()["cached_plans"] == 0


@native_only
def test_allocated_blocks_do_not_grow_with_new_schemas():
    meta = type("Meta", (), {"register": False})

    def op(i):
        attrs = {"a": fields.Int(), "b": fields.List(fields.Str()), "Meta": meta}
        S = type(f"Blk{i % 2}", (Schema,), attrs)
        S().dump({"a": 1, "b": ["x"]})

    for i in range(500):
        op(i)
    gc.collect()
    before = sys.getallocatedblocks()
    for i in range(3000):
        op(i)
    gc.collect()
    per_op = (sys.getallocatedblocks() - before) / 3000
    assert per_op < 1, per_op


@native_only
def test_plan_cache_is_reused_and_bounded():
    class S(Schema):
        a = fields.Int()

    s = S()
    s.dump({"a": 1})
    _native.reset_stats()
    for _ in range(10):
        s.dump({"a": 1})
    assert _native.stats()["plan_compiles"] == 0
    for _ in range(2000):
        S().dump({"a": 1})
    assert _native.stats()["cached_plans"] <= 512


# ----------------------------------------------------------------- no hidden per-instance state


def test_schema_has_no_slots_and_mixes_with_slotted_bases():
    assert "__slots__" not in vars(Schema)

    class Base:
        __slots__ = ("x",)

    class Mixed(Schema, Base):
        a = fields.Int()

    m = Mixed()
    assert m.dump({"a": 1}) == {"a": 1}


def test_instance_state_protocol_unchanged():
    class S(Schema):
        a = fields.Int()

    s = S()
    before = dict(vars(s))
    s.dump({"a": 1})
    s.load({"a": 1})
    assert vars(s) == before
    assert isinstance(s.__getstate__(), dict)


class CopyS(Schema):
    a = fields.Int()
    b = fields.Int()


@native_only
def test_copies_never_share_a_plan():
    s = CopyS()
    assert s.dump({"a": 1, "b": 2}) == {"a": 1, "b": 2}
    for c in (copy.copy(s), copy.deepcopy(s), pickle.loads(pickle.dumps(s))):
        c.dump_fields = {"b": c.fields["b"]}
        assert c.dump({"a": 1, "b": 2}) == {"b": 2}
        assert s.dump({"a": 1, "b": 2}) == {"a": 1, "b": 2}


# ----------------------------------------------------------------- cold start: hooks insertion


@native_only
def test_lazy_hook_tag_insertion_does_not_recompile():
    class S(Schema):
        a = fields.Int()

    s = S()
    _native.reset_stats()
    s.dump({"a": 1})  # inserts the pre_dump/post_dump tags into the _hooks defaultdict
    s.dump({"a": 1})
    s.load({"a": 1})
    s.load({"a": 1})
    st = _native.stats()
    assert st["plan_compiles"] == 1, st
    assert st["native_dumps"] == 2 and st["native_loads"] == 2


@native_only
def test_replacing_a_hook_list_still_invalidates():
    class S(Schema):
        a = fields.Int()

    s = S()
    assert s.load({"a": 1}) == {"a": 1}

    def add_one(self, data, **kw):
        data["a"] += 1
        return data

    S.add_one = add_one
    S._hooks["post_load"] = [("add_one", False, {"pass_original": False})]
    assert s.load({"a": 1}) == {"a": 2}


# ----------------------------------------------------------------- reentrancy (mutation mid-call)


@native_only
def test_mutate_fields_in_pre_load():
    def run():
        class S(Schema):
            a = fields.Int()
            b = fields.Int()
            c = fields.Int()

            @pre_load
            def mutate(self, data, **kw):
                self.load_fields.pop("b", None)
                self.fields["c"] = self.load_fields["c"] = fields.Str()
                self.load_fields["c"]._bind_to_schema("c", self)
                return data

        s = S()
        r = []
        for _ in range(2):
            try:
                r.append(s.load({"a": 1, "b": "x", "c": "y"}))
            except ValidationError as e:
                r.append(e.messages)
        return r

    assert_same(run)


@native_only
def test_rebind_dump_fields_in_pre_dump():
    def run():
        class S(Schema):
            a = fields.Int()
            b = fields.Int()

            @pre_dump
            def mutate(self, obj, **kw):
                self.dump_fields = {"b": self.fields["b"]}
                return obj

        return [S().dump({"a": 1, "b": 2}), S(many=True).dump([{"a": 1, "b": 2}] * 2)]

    assert assert_same(run)[1] == [{"b": 2}, [{"b": 2}, {"b": 2}]]


@native_only
def test_clear_hooks_during_load_skips_post_load():
    def run():
        class S(Schema):
            a = fields.Int()

            @pre_load
            def pl(self, data, **kw):
                type(self)._hooks.clear()
                return data

            @post_load
            def po(self, data, **kw):
                data["post"] = True
                return data

        return S().load({"a": 1})

    assert assert_same(run)[1] == {"a": 1}


@native_only
def test_mutate_next_field_attrs_during_dump():
    def run():
        class Mut(fields.Field):
            def _serialize(self, value, attr, obj, **kw):
                nxt = self.parent.fields["b"]
                nxt.data_key = "B2"
                nxt.dump_default = 99
                return value

        class S(Schema):
            a = Mut()
            b = fields.Int()

        s = S()
        return [s.dump({"a": 1}), s.dump({"a": 1})]

    assert assert_same(run)[1] == [{"a": 1, "B2": 99}, {"a": 1, "B2": 99}]


@native_only
def test_mutate_later_field_during_load_loop_and_many():
    def run():
        class Mut(fields.Field):
            def _deserialize(self, value, attr, data, **kw):
                nxt = self.parent.fields["b"]
                nxt.data_key = "B"
                nxt.attribute = "bb"
                return value

        class S(Schema):
            a = Mut()
            b = fields.Int()

        out = []
        for payload in ({"a": 1, "b": 2, "B": 3}, [{"a": 1, "B": "x"}, {"a": 2, "B": 4}]):
            s = S(many=isinstance(payload, list), unknown="include")
            try:
                out.append(s.load(payload))
            except ValidationError as e:
                out.append((e.messages, e.valid_data))
        return out

    assert_same(run)


@native_only
def test_dict_size_change_during_dump_loop_raises_like_reference():
    def run():
        class Mut(fields.Field):
            def _serialize(self, value, attr, obj, **kw):
                self.parent.dump_fields.pop("c", None)
                return value

        class S(Schema):
            a = Mut()
            b = fields.Int()
            c = fields.Int()

        return S().dump({"a": 1, "b": 2, "c": 3})

    native, python = both(run)
    assert native == python
    assert python[0] == "raise" and python[1] is RuntimeError


# ----------------------------------------------------------------- dynamic attributes


@native_only
def test_property_attributes_on_field_are_read_per_call():
    state = {"flag": False}

    def run():
        class Dyn(fields.Int):
            @property
            def data_key(self):
                return "K" if state["flag"] else None

            @data_key.setter
            def data_key(self, v):
                pass

            @property
            def allow_none(self):
                return not state["flag"]

            @allow_none.setter
            def allow_none(self, v):
                pass

        class S(Schema):
            a = Dyn()

        s = S()
        out = []
        for flag in (False, True, False):
            state["flag"] = flag
            for data in ({"a": None}, {"K": 5}):
                try:
                    out.append(s.load(data))
                except ValidationError as e:
                    out.append(e.messages)
            out.append(s.dump({"a": 3}))
        return out

    assert_same(run)


@native_only
def test_getattribute_override_takes_python_path_without_extra_reads():
    log = []

    def run():
        log.clear()

        class Logged(fields.Int):
            def __getattribute__(self, name):
                if not name.startswith("__"):
                    log.append(name)
                return super().__getattribute__(name)

        class S(Schema):
            a = Logged()

        s = S()
        log.clear()
        return [s.load({"a": "1"}), s.dump({"a": 2}), list(log)]

    assert_same(run)


@native_only
def test_getattribute_override_on_schema():
    def run():
        class S(Schema):
            a = fields.Int()

            def __getattribute__(self, name):
                if name == "unknown":
                    return "include"
                return super().__getattribute__(name)

        return S().load({"a": 1, "z": 2})

    assert assert_same(run)[1] == {"a": 1, "z": 2}


# ----------------------------------------------------------------- implicit exception context


@native_only
@pytest.mark.parametrize(
    ("field", "value"),
    [
        (fields.Int(error_messages={"invalid": "{input} {missing_placeholder}"}), "x"),
        (fields.Float(error_messages={"invalid": "{nope}"}), "x"),
        (fields.UUID(error_messages={"invalid_uuid": "{nope}"}), "not-a-uuid"),
        (fields.IP(error_messages={"invalid_ip": "{nope}"}), "1.2.3"),
        (fields.Decimal(error_messages={"invalid": "{nope}"}), "x"),
        (fields.TimeDelta(error_messages={"invalid": "{nope}"}), "x"),
        (fields.DateTime(error_messages={"invalid": "{nope}"}), "x"),
    ],
)
def test_make_error_failure_is_chained_to_handled_exception(field, value):
    def run():
        S = Schema.from_dict({"a": copy.deepcopy(field)})
        try:
            S().load({"a": value})
        except Exception as exc:  # noqa: BLE001
            ctx = exc.__context__
            return (type(exc), type(ctx), exc.__suppress_context__, type(exc.__cause__))
        return None

    native, python = both(run)
    assert native == python
    assert python[1][1] is not type(None)


@native_only
def test_missing_error_key_assertion_chain():
    class Bad(fields.Int):
        def _deserialize(self, value, attr, data, **kw):
            try:
                int(value)
            except ValueError as error:
                raise self.make_error("nope") from error
            return 1

    def run():
        S = Schema.from_dict({"a": Bad()})
        try:
            S().load({"a": "x"})
        except AssertionError as exc:
            return (type(exc.__cause__), type(exc.__context__), type(exc.__context__.__context__))

    assert_same(run)


# ----------------------------------------------------------------- cold start: first-use tiering


@pytest.fixture
def tiered():
    """Default (tiered) mode; conftest.py switches the session to eager mode."""
    previous = _native.set_eager(False)  # noqa: FBT003
    try:
        yield
    finally:
        _native.set_eager(previous)


class _Inner(Schema):
    x = fields.Int()


def _fresh_schema_class(*, fresh_inner=False):
    meta = type("Meta", (), {"register": False})
    inner = type("TierInner", (_Inner,), {"Meta": meta}) if fresh_inner else _Inner
    return type("Tier", (Schema,), {"a": fields.Int(), "n": fields.Nested(inner), "Meta": meta})


@native_only
def test_first_use_of_a_class_runs_python_then_compiles(tiered):
    S = _fresh_schema_class()
    s = S()
    _native.reset_stats()
    first = s.dump({"a": 1, "n": {"x": 2}})
    st = _native.stats()
    # the outer class (and the nested class, if new) ran on the Python path
    assert st["first_use_python"] >= 1, st
    assert st["native_dumps"] == 0 and st["plan_compiles"] == 0, st
    second = s.dump({"a": 1, "n": {"x": 2}})
    st = _native.stats()
    assert st["native_dumps"] == 1 and st["plan_compiles"] >= 1, st
    assert first == second == {"a": 1, "n": {"x": 2}}
    # another instance of an already-seen class compiles on its first call
    _native.reset_stats()
    S().load({"a": "3", "n": {"x": "4"}})
    st = _native.stats()
    assert st["first_use_python"] == 0 and st["native_loads"] == 1, st


@native_only
@pytest.mark.parametrize("call", ["load", "validate"])
def test_first_use_load_and_validate_do_not_compile(tiered, call):
    # load()/validate() call self._do_load() from Python: that call must stay on the Python
    # path too, otherwise the first call would compile anyway
    S = _fresh_schema_class(fresh_inner=True)
    s = S()
    _native.reset_stats()
    getattr(s, call)({"a": "1", "n": {"x": "2"}})
    st = _native.stats()
    assert st["plan_compiles"] == 0 and st["native_loads"] == 0, st
    assert st["native_validates"] == 0, st
    getattr(s, call)({"a": "1", "n": {"x": "2"}})
    st = _native.stats()
    assert st["plan_compiles"] >= 1, st
    assert st["native_loads"] + st["native_validates"] >= 1, st


@native_only
def test_first_use_results_match_python_for_every_entry_point(tiered):
    def run():
        out = []
        for call in ("dump", "load", "validate"):
            S = _fresh_schema_class()
            s = S()
            data = {"a": "x", "n": {"x": "y"}} if call != "dump" else {"a": 1, "n": {"x": 2}}
            for _ in range(2):  # first call: Python path; second: native
                try:
                    out.append(getattr(s, call)(data))
                except ValidationError as exc:
                    out.append(("error", exc.messages, exc.valid_data))
        return out

    native, python = both(run)
    assert native == python
    status, results = native
    assert status == "ok"
    for first, second in zip(results[::2], results[1::2], strict=True):
        assert first == second


@native_only
def test_first_use_keeps_no_reference_to_the_class(tiered):
    S = _fresh_schema_class()
    S().dump({"a": 1, "n": {"x": 2}})
    ref = weakref.ref(S)
    del S
    gc.collect()
    assert ref() is None


@native_only
def test_first_use_never_keeps_classes_on_python_path_when_many_are_live(tiered):
    # the remembered-class table is bounded (4096); beyond it classes compile directly instead
    # of evicting others (eviction could keep classes on the Python path forever)
    meta = type("Meta", (), {"register": False})
    classes = [type(f"Many{i}", (Schema,), {"a": fields.Int(), "Meta": meta}) for i in range(4200)]
    for c in classes:
        c().dump({"a": 1})
    _native.reset_stats()
    for c in classes:
        c().dump({"a": 1})
    st = _native.stats()
    assert st["first_use_python"] == 0 and st["native_dumps"] == 4200, st
    del classes, c
    gc.collect()


@native_only
def test_eager_mode_compiles_on_first_call(tiered):
    _native.set_eager(True)  # noqa: FBT003
    S = _fresh_schema_class()
    _native.reset_stats()
    S().dump({"a": 1, "n": {"x": 2}})
    st = _native.stats()
    assert st["first_use_python"] == 0 and st["native_dumps"] == 1, st


@native_only
def test_eager_env_var():
    code = (
        "import marshmallow as m\nfrom marshmallow import _native\n"
        "class S(m.Schema):\n    a = m.fields.Int()\n"
        "S().dump({'a': 1}); st = _native.stats()\n"
        "print(st['first_use_python'], st['native_dumps'])"
    )
    assert _run(code, env={"MARSHMALLOW_NATIVE_EAGER": "0"}) == "1 0"
    assert _run(code, env={"MARSHMALLOW_NATIVE_EAGER": "1"}) == "0 1"


# ----------------------------------------------------------------- strptime: CPython decides failures


@native_only
@pytest.mark.parametrize(
    ("fmt", "value"),
    [
        ("%Y-%m-%dT%H:%M:%S%z", "2000-01-01T00:00:00"),  # 3.15: %z may match an empty offset
        ("%Y-%m-%dT%H:%M:%S%z", "2000-01-01T00:00:00+0530"),
        ("%Y-%m-%dT%H:%M:%S%:z", "2000-01-01T00:00:00+05:30"),  # %:z is new in 3.15
        ("%Y-%m-%d", "2000-13-01"),
        ("%Y-%m-%d", "nope"),
    ],
)
@pytest.mark.parametrize("field_cls", [fields.DateTime, fields.Date, fields.Time])
def test_strptime_matches_cpython_including_error_cause(field_cls, fmt, value):
    class S(Schema):
        d = field_cls(format=fmt)

    def run():
        try:
            return ("ok", S().load({"d": value}))
        except ValidationError as exc:
            cause = exc.__cause__
            return ("err", exc.messages, type(cause), str(cause))

    native, python = both(run)
    assert native == python


# ----------------------------------------------------------------- fromisoformat: CPython decides failures


@native_only
@pytest.mark.parametrize(
    ("field_cls", "value"),
    [
        (fields.Time, "240Z"),  # 3.14+: hour 24 is accepted (-> 00:00)
        (fields.Time, "24:00:00"),
        (fields.Time, "24:00:01"),
        (fields.DateTime, "2000-12-31T24:00:00"),  # 3.14+: next day
        (fields.DateTime, "2000-01-01T24:00:01"),
        (fields.DateTime, "2000-01-01T25:00"),
        (fields.Date, "2000-02-30"),
        (fields.Date, "x"),
        (fields.Time, "12:3"),
    ],
)
def test_fromisoformat_matches_cpython_including_error_cause(field_cls, value):
    class S(Schema):
        d = field_cls()

    def run():
        try:
            return ("ok", S().load({"d": value}))
        except ValidationError as exc:
            cause = exc.__cause__
            return ("err", exc.messages, type(cause), str(cause))

    native, python = both(run)
    assert native == python


@native_only
@pytest.mark.parametrize(
    ("field_cls", "value"),
    [
        (fields.Time, "00-0060"),  # 3.15: offset minutes >= 60 are rejected
        (fields.Time, "12:00+01:60"),
        (fields.DateTime, "2000-01-01T00:00-0060"),
        (fields.DateTime, "2000-01-01T00:00+05:30"),
    ],
)
def test_fromisoformat_offsets_match_cpython(field_cls, value):
    class S(Schema):
        d = field_cls()

    def run():
        try:
            return ("ok", S().load({"d": value}))
        except ValidationError as exc:
            return ("err", exc.messages, type(exc.__cause__), str(exc.__cause__))

    native, python = both(run)
    assert native == python


@native_only
@pytest.mark.parametrize(
    ("field_cls", "value"),
    [
        # empty fraction: accepted by 3.12, 3.13.12 and 3.14.3, rejected by 3.13.18 and 3.14.11
        (fields.Time, "00:00:00.Z"),
        (fields.Time, "00:00:00,+01:00"),
        (fields.DateTime, "2020-01-01T00:00:00.Z"),
        (fields.DateTime, "2020-01-01T00:00:00,+01:00"),
    ],
)
def test_fromisoformat_empty_fraction_matches_cpython(field_cls, value):
    class S(Schema):
        d = field_cls()

    def run():
        try:
            return ("ok", S().load({"d": value}))
        except ValidationError as exc:
            return ("err", exc.messages, type(exc.__cause__), str(exc.__cause__))

    native, python = both(run)
    assert native == python


# ----------------------------------------------------------------- containers: inner fields swapped mid-iteration
# The reference reads ``self.inner`` / ``self.key_field`` / ``self.value_field`` for every item, so
# a field replaced by user code while the container iterates applies from the next item on.


def _capture(fn, *args):
    try:
        return ("ok", fn(*args))
    except ValidationError as exc:
        return ("err", exc.messages, exc.valid_data)


@native_only
def test_list_inner_swapped_mid_dump():
    def run():
        class Swap(fields.Int):
            def _serialize(self, value, attr, obj, **kw):
                self.parent.inner = fields.Str()
                self.parent.inner._bind_to_schema(attr, self.parent)
                return super()._serialize(value, attr, obj, **kw)

        class S(Schema):
            xs = fields.List(Swap())

        s = S()
        return [s.dump({"xs": [1, 2, 3]}), s.dump({"xs": [4, 5]})]

    out = assert_same(run)
    assert out == ("ok", [{"xs": [1, "2", "3"]}, {"xs": ["4", "5"]}])


@native_only
def test_list_inner_swapped_mid_load():
    def run():
        class Swap(fields.Int):
            def _deserialize(self, value, attr, data, **kw):
                self.parent.inner = fields.Str()
                self.parent.inner._bind_to_schema(attr, self.parent)
                return super()._deserialize(value, attr, data, **kw)

        class S(Schema):
            xs = fields.List(Swap())

        s = S()
        return [_capture(s.load, {"xs": ["1", "2", 3]}), _capture(s.load, {"xs": ["4", 5]})]

    assert_same(run)


@native_only
def test_dict_value_field_swapped_mid_dump_and_load():
    def run():
        class SwapOut(fields.Int):
            def _serialize(self, value, attr, obj, **kw):
                self.parent.value_field = fields.Str()
                return super()._serialize(value, attr, obj, **kw)

        class SwapIn(fields.Int):
            def _deserialize(self, value, attr, data, **kw):
                self.parent.value_field = fields.Str()
                return super()._deserialize(value, attr, data, **kw)

        class S(Schema):
            d = fields.Dict(keys=fields.Str(), values=SwapOut())

        class L(Schema):
            d = fields.Dict(keys=fields.Str(), values=SwapIn())

        return [
            S().dump({"d": {"a": 1, "b": 2, "c": 3}}),
            _capture(L().load, {"d": {"a": "1", "b": 2, "c": 3}}),
        ]

    assert_same(run)


@native_only
def test_dict_key_field_swapped_mid_load():
    def run():
        class SwapKey(fields.Str):
            def _deserialize(self, value, attr, data, **kw):
                self.parent.key_field = fields.Int()
                return super()._deserialize(value, attr, data, **kw)

        class S(Schema):
            d = fields.Dict(keys=SwapKey(), values=fields.Int())

        return [_capture(S().load, {"d": {"a": 1, "x": 2}})]

    out = assert_same(run)
    assert out[1][0][0] == "err"  # "x" now goes through Int: "Not a valid integer."


@native_only
def test_dict_value_field_and_mapping_type_changed_during_keys():
    def run():
        class K(fields.Str):
            def _serialize(self, value, attr, obj, **kw):
                self.parent.value_field = None
                self.parent.mapping_type = list.__class__("M", (dict,), {})
                return super()._serialize(value, attr, obj, **kw)

        class S(Schema):
            d = fields.Dict(keys=K(), values=fields.Int())

        r = S().dump({"d": {"a": "1"}})["d"]
        return [type(r).__name__, dict(r)]

    out = assert_same(run)
    assert out == ("ok", ["M", {"a": "1"}])


@native_only
def test_unswapped_containers_stay_native():
    class S(Schema):
        xs = fields.List(fields.Int())
        d = fields.Dict(keys=fields.Str(), values=fields.Int())

    s = S()
    s.dump({"xs": [1], "d": {"a": 1}})
    _native.reset_stats()
    assert s.dump({"xs": [1, 2], "d": {"a": 1}}) == {"xs": [1, 2], "d": {"a": 1}}
    assert s.load({"xs": ["1"], "d": {"a": "2"}}) == {"xs": [1], "d": {"a": 2}}
    st = _native.stats()
    assert st["native_dumps"] == 1 and st["native_loads"] == 1 and st["custom_field_calls"] == 0, st


# ----------------------------------------------------------------- field loop: same-size key swap mid-loop
# The reference keeps iterating its own ``self.dump_fields.items()`` / ``self.load_fields.items()``
# iterator; after a same-size key swap CPython raises "dictionary keys changed during iteration"
# or skips/visits entries depending on the dict's entry layout. The native loop must continue with
# an iterator in exactly that state.


class _MyDict(dict):
    pass


def _swap_schema(victim, phase, mapping_cls=dict, dicts=("dump_fields", "load_fields")):
    class Swapper(fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            if phase == "dump":
                self._swap()
            return super()._serialize(value, attr, obj, **kw)

        def _deserialize(self, value, attr, data, **kw):
            if phase == "load":
                self._swap()
            return super()._deserialize(value, attr, data, **kw)

        def _swap(self):
            name = "dump_fields" if phase == "dump" else "load_fields"
            d = getattr(self.parent, name)
            if victim in d:
                del d[victim]
                z = fields.Int()
                z._bind_to_schema("z", self.parent)
                d["z"] = z

    class S(Schema):
        a = Swapper()
        b = fields.Int()
        c = fields.Int()

    s = S()
    for name in dicts:
        if mapping_cls is not dict:
            setattr(s, name, mapping_cls(getattr(s, name)))
    return s


def _run_swap(victim, phase, mapping_cls=dict):
    s = _swap_schema(victim, phase, mapping_cls)
    try:
        if phase == "dump":
            return ("ok", s.dump({"a": 1, "b": 2, "c": 3, "z": 26}))
        return ("ok", s.load({"a": "1", "b": "2", "c": "3", "z": "26"}))
    except RuntimeError as exc:
        return ("runtime", str(exc))
    except ValidationError as exc:
        return ("invalid", exc.messages)


@native_only
@pytest.mark.parametrize("mapping_cls", [dict, _MyDict])
@pytest.mark.parametrize("victim", ["a", "b", "c"])
@pytest.mark.parametrize("phase", ["dump", "load"])
def test_same_size_key_swap_in_field_loop(phase, victim, mapping_cls):
    native, python = both(lambda: _run_swap(victim, phase, mapping_cls))
    assert native == python
    if victim == "a" and mapping_cls is dict:
        assert native[1][0] == "runtime"  # dictionary keys changed during iteration


@native_only
def test_same_size_key_swap_with_reentrant_loop_over_same_dict():
    def run():
        class Reenter(fields.Int):
            def _serialize(self, value, attr, obj, **kw):
                if obj.get("depth", 0) == 0:
                    # a nested dump over the same schema (same dump_fields dict) is running
                    # while the outer loop is suspended in this field
                    inner = self.parent.dump({"a": 5, "b": 6, "c": 7, "depth": 1})
                    d = self.parent.dump_fields
                    del d["c"]
                    z = fields.Int()
                    z._bind_to_schema("z", self.parent)
                    d["z"] = z
                    return inner
                return super()._serialize(value, attr, obj, **kw)

        class S(Schema):
            a = Reenter()
            b = fields.Int()
            c = fields.Int()

        try:
            return ("ok", S().dump({"a": 1, "b": 2, "c": 3, "z": 26}))
        except RuntimeError as exc:
            return ("runtime", str(exc))

    assert_same(run)
