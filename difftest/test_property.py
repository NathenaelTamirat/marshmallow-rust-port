"""Property-based differential tests (Hypothesis).

* random schemas (fields/options/validators/nesting/Meta/hooks/ctor options) built
  identically for both implementations from a JSON-able spec, exercised with
  dump / load / validate (single and many) on generated valid-ish + adversarial data;
* leaf level: every built-in field factory's ``deserialize``/``_deserialize``/
  ``_serialize``/``serialize``, every validator ``__call__``, ``utils.*``,
  ``ErrorStore``/``merge_errors``, ``OrderedSet`` and ``class_registry`` on random inputs.

Seed policy: the ``difftest`` Hypothesis profile (conftest) uses ``derandomize=True``
and ``database=None`` so runs are reproducible; ``--difftest-examples=N`` scales the
number of examples; ``--difftest-random --hypothesis-seed=S`` explores new inputs.

Every failure is minimised by Hypothesis; the minimal case is written to
``difftest/regressions/<kind>-<hash>.json`` and replayed forever by
``test_regressions.py``.
"""

from __future__ import annotations

import copy
import functools

from hypothesis import given
from hypothesis import strategies as st

import codec
import harness
import strategies as S
import test_fields
import test_validators

_LAST_FAILURE: dict[str, tuple] = {}


def _regressing(kind):
    """Wrap a Hypothesis test: remember the last failing case (Hypothesis replays the
    minimal example last) and persist it as a regression file."""

    def deco(inner):
        @functools.wraps(inner)
        def outer():
            _LAST_FAILURE.pop(kind, None)
            try:
                inner()
            except BaseException:
                if kind in _LAST_FAILURE:
                    case, report = _LAST_FAILURE[kind]
                    try:
                        path = codec.save_regression(kind, case, report)
                        print(f"\n[difftest] minimised failing case saved to {path}")
                    except Exception as e:  # noqa: BLE001
                        print(f"\n[difftest] could not save regression: {e!r}")
                raise

        outer.hypothesis_inner = inner
        return outer

    return deco


def check_case(kind, case):
    """Run one case through the right scenario and assert sameness."""
    fn = RUNNERS[kind]
    cmp = harness.compare(fn, copy.deepcopy(case) if kind not in ("leaf_value",) else case)
    if not cmp.equal:
        report = cmp.report(kind)
        _LAST_FAILURE[kind] = (case, report)
        raise harness.Mismatch(report)
    return cmp


# ------------------------------------------------------------------ random schemas


def run_schema_case(m, case):
    spec, ctor = case["spec"], case["ctor"]
    out = []
    cls = m.capture(S.build_schema, m, spec)
    if not cls.ok:
        return [("build", cls)]
    kw = {k: v for k, v in ctor.items() if v not in (None, [])}
    inst = m.capture(cls.value, **kw)
    out.append(("ctor", inst if not inst.ok else "ok"))
    if not inst.ok:
        return out
    s = inst.value
    load = case["load"]
    dump = case["dump"]
    out.append(("load", m.capture(s.load, copy.deepcopy(load))))
    out.append(("load-many", m.capture(s.load, [copy.deepcopy(load), copy.deepcopy(load)], many=True)))
    out.append(("load-partial", m.capture(s.load, copy.deepcopy(load), partial=True)))
    out.append(("validate", m.capture(s.validate, copy.deepcopy(load))))
    out.append(("dump", m.capture(s.dump, copy.deepcopy(dump))))
    out.append(("dump-many", m.capture(s.dump, [copy.deepcopy(dump)], many=True)))
    out.append(("dump-obj", m.capture(s.dump, _to_obj(copy.deepcopy(dump)))))
    out.append(("log", list(m.log)))
    return out


def _to_obj(d):
    from values import Obj

    if isinstance(d, dict) and all(isinstance(k, str) and k.isidentifier() for k in d):
        return Obj(**d)
    return d


@st.composite
def schema_cases(draw):
    spec = draw(S.schema_spec())
    ctor = draw(S.CTOR_SPECS)
    load = draw(S.data_for(spec, load=True))
    dump = draw(S.data_for(spec, load=False))
    return {"spec": spec, "ctor": ctor, "load": load, "dump": dump}


@_regressing("schema")
@given(case=schema_cases())
def test_random_schemas(case):
    check_case("schema", case)


# ------------------------------------------------------------------ leaf: fields

FIELD_IDS = [i for i, _ in test_fields.FACTORIES]
FIELD_FACTORIES = dict(test_fields.FACTORIES)


def run_field_case(m, case):
    factory = FIELD_FACTORIES[case["field"]]
    v = case["value"]
    sch = m.Schema.from_dict({"f": factory(m)})()
    f = sch.fields.get("f") or sch.declared_fields["f"]
    unbound = factory(m)
    return [
        m.capture(f.deserialize, copy.deepcopy(v)),
        m.capture(f._deserialize, copy.deepcopy(v), "f", {"f": v}),
        m.capture(f._serialize, copy.deepcopy(v), "f", {"f": v}),
        m.capture(f.serialize, "f", {"f": copy.deepcopy(v)}),
        m.capture(unbound.deserialize, copy.deepcopy(v)),
        m.capture(unbound._serialize, copy.deepcopy(v), None, None),
    ]


@_regressing("field")
@given(case=st.fixed_dictionaries({"field": st.sampled_from(FIELD_IDS), "value": S.values}))
def test_leaf_fields(case):
    check_case("field", case)


# ------------------------------------------------------------------ leaf: validators

VALIDATOR_IDS = [i for i, _ in test_validators.VALIDATORS]
VALIDATOR_FACTORIES = dict(test_validators.VALIDATORS)


def run_validator_case(m, case):
    v = VALIDATOR_FACTORIES[case["validator"]](m)
    return [m.capture(v, copy.deepcopy(case["value"]))]


@_regressing("validator")
@given(case=st.fixed_dictionaries({
    "validator": st.sampled_from(VALIDATOR_IDS),
    "value": S.values | st.text(alphabet="ab@.:/-_1xyz[]", max_size=20),
}))
def test_leaf_validators(case):
    check_case("validator", case)


@_regressing("validator_spec")
@given(case=st.fixed_dictionaries({"spec": S.VALIDATOR_SPECS, "value": S.values}))
def test_leaf_validator_specs(case):
    check_case("validator_spec", case)


def run_validator_spec_case(m, case):
    v = m.capture(S.build_validator, m, case["spec"])
    if not v.ok:
        return [v]
    return [m.capture(v.value, copy.deepcopy(case["value"])), repr(v.value).split(" at 0x")[0]]


# ------------------------------------------------------------------ leaf: utils

KEYS = st.sampled_from(["a", "b", "a.b", "a.b.c", "0", "x.0", "", ".", "a..b", "__class__", "real"])


def run_utils_case(m, case):
    u = m.utils
    op, a, b = case["op"], case["a"], case["b"]
    if op == "get_value":
        return [m.capture(u.get_value, a, b), m.capture(u.get_value, a, b, default="D")]
    if op == "set_value":
        d = a if isinstance(a, dict) else {}
        return [m.capture(u.set_value, d, b, "V"), d]
    if op == "predicates":
        return [m.capture(getattr(u, p), a) for p in ("is_generator", "is_iterable_but_not_string",
                                                      "is_sequence_but_not_string", "is_collection")]
    if op == "timestamps":
        return [m.capture(getattr(u, p), a) for p in ("from_timestamp", "from_timestamp_ms", "timestamp",
                                                      "timestamp_ms", "is_aware", "timedelta_to_microseconds")]
    if op == "text":
        return [m.capture(u.ensure_text_type, a), m.capture(u.callable_or_raise, a)]
    if op == "pluck":
        return [m.capture(u.pluck, a, b)]
    raise ValueError(op)


@_regressing("utils")
@given(case=st.one_of(
    st.fixed_dictionaries({"op": st.just("get_value"), "a": S.values | st.dictionaries(
        st.sampled_from(["a", "b", "x"]), S.values | st.dictionaries(st.sampled_from(["b", "c", "0"]), S.values),
        max_size=3), "b": KEYS}),
    st.fixed_dictionaries({"op": st.just("set_value"), "a": st.dictionaries(st.sampled_from(["a", "b"]), S.values,
                                                                            max_size=2), "b": KEYS}),
    st.fixed_dictionaries({"op": st.sampled_from(["predicates", "timestamps", "text"]), "a": S.values,
                           "b": st.none()}),
    st.fixed_dictionaries({"op": st.just("timestamps"), "a": st.floats() | st.integers(-10**12, 10**15) |
                           st.datetimes(timezones=S.TZS) | st.timedeltas(), "b": st.none()}),
    st.fixed_dictionaries({"op": st.just("pluck"), "a": st.lists(st.dictionaries(st.sampled_from(["a", "b"]),
                                                                                 S.json_scalars), max_size=3),
                           "b": st.sampled_from(["a", "b"])}),
))
def test_leaf_utils(case):
    check_case("utils", case)


# ------------------------------------------------------------------ leaf: error store

messages = st.recursive(
    st.text(max_size=3),
    lambda ch: st.lists(ch, max_size=3) | st.dictionaries(st.sampled_from(["a", "b", "_schema", 0, 1]), ch,
                                                          max_size=3),
    max_leaves=6,
)


def run_errors_case(m, case):
    es = m.error_store
    out = [m.capture(es.merge_errors, copy.deepcopy(case["a"]), copy.deepcopy(case["b"]))]
    store = es.ErrorStore()
    for msg, field, index in case["ops"]:
        out.append(m.capture(store.store_error, copy.deepcopy(msg), field, index))
        out.append(copy.deepcopy(store.errors))
    out.append(m.capture(es.copy_containers, copy.deepcopy(case["a"])))
    ve = m.capture(m.ValidationError, copy.deepcopy(case["a"]), field_name=case["ops"][0][1] if case["ops"] else "_schema")
    out.append(ve)
    if ve.ok:
        out.append(m.capture(ve.value.normalized_messages))
        out.append(m.capture(lambda: ve.value.messages_dict))
        out.append(str(ve.value))
    return out


@_regressing("errors")
@given(case=st.fixed_dictionaries({
    "a": messages, "b": messages,
    "ops": st.lists(st.tuples(messages, st.sampled_from(["_schema", "a", "b", "x"]), st.none() | st.integers(0, 2)),
                    max_size=4),
}))
def test_leaf_error_store(case):
    check_case("errors", case)


# ------------------------------------------------------------------ leaf: OrderedSet

OS_OPS = st.lists(st.tuples(st.sampled_from(["add", "discard", "pop", "pop_first", "ior", "and", "sub", "or",
                                             "eq", "eq_set", "contains", "reversed", "len", "repr", "xor", "le"]),
                            st.integers(0, 6) | st.text("abc", max_size=2),
                            st.lists(st.integers(0, 6), max_size=4)), max_size=12)


def run_orderedset_case(m, case):
    OS = m.orderedset.OrderedSet
    s = OS(case["init"])
    out = []
    for op, x, other in case["ops"]:
        if op == "add":
            r = m.capture(s.add, x)
        elif op == "discard":
            r = m.capture(s.discard, x)
        elif op == "pop":
            r = m.capture(s.pop)
        elif op == "pop_first":
            r = m.capture(s.pop, last=False)
        elif op == "ior":
            def f():
                nonlocal s
                s |= other
                return s
            r = m.capture(f)
        elif op == "and":
            r = m.capture(lambda: s & OS(other))
        elif op == "sub":
            r = m.capture(lambda: s - OS(other))
        elif op == "or":
            r = m.capture(lambda: s | OS(other))
        elif op == "xor":
            r = m.capture(lambda: s ^ OS(other))
        elif op == "le":
            r = m.capture(lambda: s <= OS(other))
        elif op == "eq":
            r = m.capture(lambda: s == OS(other))
        elif op == "eq_set":
            r = m.capture(lambda: s == set(other))
        elif op == "contains":
            r = x in s
        elif op == "reversed":
            r = list(reversed(s))
        elif op == "len":
            r = len(s)
        else:
            r = repr(s)
        out.append((op, r, list(s)))
    return out


@_regressing("orderedset")
@given(case=st.fixed_dictionaries({"init": st.none() | st.lists(st.integers(0, 6) | st.text("abc", max_size=2),
                                                                max_size=5), "ops": OS_OPS}))
def test_leaf_orderedset(case):
    check_case("orderedset", case)


# ------------------------------------------------------------------ leaf: class registry

REG_OPS = st.lists(st.tuples(st.sampled_from(["register", "get", "get_all"]),
                             st.sampled_from(["A", "B", "mod1.A", "mod2.A", "C"]),
                             st.sampled_from(["mod1", "mod2", "mod3"])), max_size=10)


def run_registry_case(m, case):
    reg = m.class_registry
    saved = dict(reg._registry)
    reg._registry.clear()
    classes = {}
    out = []
    try:
        for op, name, module in case["ops"]:
            if op == "register":
                key = (name, module)
                cls = classes.get(key) or type(name.split(".")[-1], (), {"__module__": module})
                classes[key] = cls
                out.append(m.capture(reg.register, name.split(".")[-1], cls))
            elif op == "get":
                out.append(m.capture(reg.get_class, name))
            else:
                out.append(m.capture(reg.get_class, name, all=True))
            out.append(sorted((k, [c.__module__ + "." + c.__qualname__ for c in v]) for k, v in reg._registry.items()))
    finally:
        reg._registry.clear()
        reg._registry.update(saved)
    return out


@_regressing("registry")
@given(case=st.fixed_dictionaries({"ops": REG_OPS}))
def test_leaf_class_registry(case):
    check_case("registry", case)


RUNNERS = {
    "schema": run_schema_case,
    "field": run_field_case,
    "validator": run_validator_case,
    "validator_spec": run_validator_spec_case,
    "utils": run_utils_case,
    "errors": run_errors_case,
    "orderedset": run_orderedset_case,
    "registry": run_registry_case,
}
