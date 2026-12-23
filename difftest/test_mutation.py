"""State mutation after instantiation and repeated calls.

The port caches compiled native "plans" per schema instance.  These scenarios
mutate fields/schemas/options/containers *after* a first dump/load (so a plan exists)
and check the next call observes the mutation exactly like the reference does.
Also: repeated calls alternating many/partial/unknown, concurrent dumps/loads from
threads, and class-level monkeypatching.
"""

from __future__ import annotations

import collections

import harness
import values as V


def _s(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str()
        c = m.fields.List(m.fields.Int())

    return S


def sc_mutate_field_flags(m):
    s = _s(m)()
    out = [s.load({"a": 1}), s.dump({"a": 1, "b": "x"})]
    s.fields["a"].required = True
    out.append(m.capture(s.load, {}))
    s.fields["b"].allow_none = True
    out.append(m.capture(s.load, {"a": 1, "b": None}))
    s.fields["b"].load_default = "LD"
    out.append(m.capture(s.load, {"a": 1}))
    s.fields["b"].dump_default = "DD"
    out.append(s.dump({"a": 1}))
    s.fields["a"].data_key = "AA"
    out.append(m.capture(s.load, {"AA": 2}))
    out.append(s.dump({"a": 3}))
    s.fields["a"].attribute = "zz"
    out.append(m.capture(s.load, {"AA": 2}))
    out.append(s.dump({"zz": 4}))
    s.fields["a"].error_messages = {**s.fields["a"].error_messages, "invalid": "changed!"}
    out.append(m.capture(s.load, {"AA": "x"}))
    s.fields["a"].error_messages["invalid"] = "changed in place!"
    out.append(m.capture(s.load, {"AA": "x"}))
    return out


def sc_mutate_validators_list_in_place(m):
    s = _s(m)()
    out = [s.load({"a": 50})]
    s.fields["a"].validators.append(m.validate.Range(max=10))
    out.append(m.capture(s.load, {"a": 50}))
    s.fields["a"].validators.insert(0, lambda v: (_ for _ in ()).throw(m.ValidationError("first")))
    out.append(m.capture(s.load, {"a": 50}))
    s.fields["a"].validators.clear()
    out.append(m.capture(s.load, {"a": 50}))
    s.fields["c"].inner.validators.append(m.validate.OneOf([1]))
    out.append(m.capture(s.load, {"c": [1, 2]}))
    s.fields["b"].pre_load.append(str.strip)
    s.fields["b"].post_load.append(str.title)
    out.append(m.capture(s.load, {"b": "  hello world "}))
    return out


def sc_mutate_inner_field(m):
    s = _s(m)()
    out = [s.load({"c": ["1"]}), s.dump({"c": [1]})]
    s.fields["c"].inner = m.fields.Str()
    out.append(m.capture(s.load, {"c": [1, "x"]}))
    out.append(m.capture(s.dump, {"c": [1]}))
    s.fields["c"].inner.allow_none = True
    out.append(m.capture(s.load, {"c": [None]}))
    return out


def sc_replace_fields_dicts(m):
    s = _s(m)()
    out = [s.load({"a": 1}), s.dump({"a": 1})]
    s.fields["d"] = m.fields.Int()
    s.load_fields["d"] = s.fields["d"]
    s.dump_fields["d"] = s.fields["d"]
    out.append(m.capture(s.load, {"a": 1, "d": "2"}))
    out.append(m.capture(s.dump, {"a": 1, "d": 2}))
    del s.dump_fields["a"]
    out.append(m.capture(s.dump, {"a": 1, "d": 2}))
    s.load_fields.pop("b")
    out.append(m.capture(s.load, {"a": 1, "b": "x"}))
    s.dump_fields = {"b": s.fields["b"]}
    out.append(m.capture(s.dump, {"a": 1, "b": "x"}))
    s.load_fields = collections.OrderedDict([("c", s.fields["c"]), ("a", s.fields["a"])])
    out.append(m.capture(s.load, {"a": 1, "c": [2]}))
    return out


def sc_mutate_schema_attrs(m):
    s = _s(m)()
    out = [s.load({"a": 1}), m.capture(s.load, {"zz": 1})]
    s.unknown = m.INCLUDE
    out.append(m.capture(s.load, {"zz": 1}))
    s.unknown = m.EXCLUDE
    out.append(m.capture(s.load, {"zz": 1}))
    s.many = True
    out.append(m.capture(s.load, [{"a": 1}]))
    out.append(m.capture(s.dump, [{"a": 1}]))
    s.many = False
    s.partial = True
    s.fields["a"].required = True
    out.append(m.capture(s.load, {}))
    s.partial = ("b",)
    out.append(m.capture(s.load, {}))
    s.dict_class = collections.OrderedDict
    out.append(m.capture(s.dump, {"a": 1}))
    out.append(m.capture(s.load, {"a": 1}))
    s.error_messages["unknown"] = "mutated unknown"
    s.unknown = m.RAISE
    out.append(m.capture(s.load, {"a": 1, "q": 2}))
    s.error_messages = {**s.error_messages, "type": "mutated type"}
    out.append(m.capture(s.load, 5))
    return out


def sc_mutate_opts(m):
    class S(m.Schema):
        a = m.fields.Int()
        l = m.fields.List(m.fields.Int())

    s = S(many=True)
    out = [m.capture(s.load, [{"a": "x"}, {"l": ["y"]}])]
    s.opts.index_errors = False  # class-level opts object shared by instances
    out.append(m.capture(s.load, [{"a": "x"}, {"l": ["y"]}]))
    out.append(m.capture(S(many=True).load, [{"a": "x"}]))
    s.opts.index_errors = True
    return out


def sc_monkeypatch_get_attribute_after_first_dump(m):
    class S(m.Schema):
        a = m.fields.Int()

    s = S()
    out = [s.dump({"a": 1})]
    s.get_attribute = lambda obj, attr, default: 99  # instance attribute
    out.append(m.capture(s.dump, {"a": 1}))
    del s.get_attribute
    out.append(s.dump({"a": 1}))
    S.get_attribute = lambda self, obj, attr, default: 77  # class attribute on subclass
    out.append(m.capture(s.dump, {"a": 1}))
    out.append(m.capture(S().dump, {"a": 1}))
    return out


def sc_monkeypatch_handle_error_after_first_load(m):
    class S(m.Schema):
        a = m.fields.Int()

    s = S()
    out = [m.capture(s.load, {"a": "x"})]

    def he(self, error, data, *, many, **kwargs):
        raise RuntimeError("patched handle_error")

    S.handle_error = he
    out.append(m.capture(s.load, {"a": "x"}))
    return out


def sc_monkeypatch_field_class_methods(m):
    class MyInt(m.fields.Integer):
        pass

    class S(m.Schema):
        a = MyInt()
        b = m.fields.Integer()

    s = S()
    out = [s.load({"a": "1", "b": "2"}), s.dump({"a": 1, "b": 2})]
    MyInt._deserialize = lambda self, value, attr, data, **kw: ("patched", value)
    MyInt._serialize = lambda self, value, attr, obj, **kw: ("patched-ser", value)
    out.append(m.capture(s.load, {"a": "1", "b": "2"}))
    out.append(m.capture(s.dump, {"a": 1, "b": 2}))
    s.fields["b"]._deserialize = lambda value, attr, data, **kw: ("instance-patched", value)
    out.append(m.capture(s.load, {"a": "1", "b": "2"}))
    s.fields["b"].deserialize = lambda value, attr=None, data=None, **kw: "whole-deserialize-patched"
    out.append(m.capture(s.load, {"a": "1", "b": "2"}))
    return out


def sc_mutate_boolean_truthy_sets(m):
    class S(m.Schema):
        b = m.fields.Boolean()
        c = m.fields.Boolean(truthy={"si"}, falsy={"no"})

    s = S()
    out = [m.capture(s.load, {"b": "si", "c": "si"})]
    s.fields["c"].truthy.add("oui")
    out.append(m.capture(s.load, {"c": "oui"}))
    s.fields["b"].truthy = {"si"}
    out.append(m.capture(s.load, {"b": "si"}))
    s.fields["b"].falsy = set()
    out.append(m.capture(s.load, {"b": "0"}))
    return out


def sc_mutate_number_options(m):
    class S(m.Schema):
        i = m.fields.Integer()
        f = m.fields.Float()
        d = m.fields.Decimal()
        dtm = m.fields.DateTime()

    s = S()
    out = [s.load({"i": 1.0, "f": "nan" if False else 1, "d": "1.234"}), s.dump({"i": 1, "f": 1.5, "d": 1})]
    s.fields["i"].strict = True
    s.fields["i"].as_string = True
    s.fields["f"].allow_nan = True
    s.fields["f"].as_string = True
    import decimal

    s.fields["d"].places = decimal.Decimal("0.1")
    s.fields["d"].as_string = True
    s.fields["dtm"].format = "%Y"
    out.append(m.capture(s.load, {"i": 1.0, "f": "nan", "d": "1.26", "dtm": "2021"}))
    out.append(m.capture(s.dump, {"i": 1, "f": 1.5, "d": "1.26", "dtm": V.DT_NAIVE}))
    return out


def sc_nested_schema_mutation(m):
    class C(m.Schema):
        x = m.fields.Int()

    class S(m.Schema):
        c = m.fields.Nested(C)

    s = S()
    out = [s.load({"c": {"x": 1}}), s.dump({"c": {"x": 2}})]
    s.fields["c"].schema.fields["x"].validators.append(m.validate.Range(max=0))
    out.append(m.capture(s.load, {"c": {"x": 1}}))
    s.fields["c"].schema.unknown = m.INCLUDE
    out.append(m.capture(s.load, {"c": {"x": -1, "y": 2}}))
    s.fields["c"].many = True
    out.append(m.capture(s.load, {"c": [{"x": -1}]}))
    out.append(m.capture(s.dump, {"c": [{"x": -1}]}))
    s.fields["c"].unknown = m.EXCLUDE
    out.append(m.capture(s.load, {"c": [{"x": -1, "zz": 1}]}))
    return out


def sc_repeated_calls_varying_args(m):
    class C(m.Schema):
        x = m.fields.Int(required=True)

    class S(m.Schema):
        a = m.fields.Int(required=True)
        c = m.fields.Nested(C)

    s = S()
    seq = [
        dict(), dict(many=True), dict(partial=True), dict(unknown=m.INCLUDE), dict(partial=("c.x",)),
        dict(many=True, partial=True), dict(), dict(unknown=m.EXCLUDE, partial=("a",)), dict(many=False),
    ]
    payloads = [{"c": {}, "z": 1}, [{"c": {}}, {"a": 1, "c": {"x": 1}}]]
    out = []
    for _ in range(3):
        for kw in seq:
            for p in payloads:
                out.append((repr(kw), m.capture(s.load, p, **kw)))
                out.append((repr(kw), "v", m.capture(s.validate, p, **{k: v for k, v in kw.items() if k != "unknown"})))
            out.append(m.capture(s.dump, payloads[1] if kw.get("many") else payloads[0], many=kw.get("many")))
    return out


def sc_many_instances_same_class(m):
    S = _s(m)
    a, b = S(), S(only=("a",))
    out = [a.dump({"a": 1, "b": "x"}), b.dump({"a": 1, "b": "x"})]
    a.fields["a"].data_key = "A"
    out += [a.dump({"a": 1}), b.dump({"a": 1}), S().dump({"a": 1})]
    return out


def sc_declared_fields_mutation_class_level(m):
    class S(m.Schema):
        a = m.fields.Int()

    out = [S().dump({"a": 1, "b": 2})]
    S._declared_fields["b"] = m.fields.Str()
    out.append(S().dump({"a": 1, "b": 2}))
    return out


def sc_threads_dump_load(m):
    class C(m.Schema):
        x = m.fields.Int()
        y = m.fields.DateTime()

    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Str()
        c = m.fields.Nested(C, many=True)

        @m.post_dump
        def pd(self, data, **kw):
            data["n"] = len(data)
            return data

    s = S()
    objs = [{"a": i, "b": str(i), "c": [{"x": j, "y": V.DT_UTC} for j in range(5)]} for i in range(200)]
    dumped = s.dump(objs, many=True)
    dump_results = harness.run_threads(lambda: s.dump(objs, many=True), 8)
    load_results = harness.run_threads(lambda: m.capture(s.load, dumped, many=True, unknown=m.EXCLUDE), 8)
    bad = [{"a": "x"}] * 50
    err_results = harness.run_threads(lambda: m.capture(s.load, bad, many=True), 8)
    return [dumped, dump_results, load_results, err_results]


def sc_threads_first_use_race(m):
    """Plan compilation racing in several threads on a fresh schema instance."""
    out = []
    for _ in range(5):
        class S(m.Schema):
            a = m.fields.Int()
            b = m.fields.List(m.fields.Nested(lambda: T()))

        class T(m.Schema):
            z = m.fields.Float()

        s = S()
        res = harness.run_threads(lambda: s.dump({"a": 1, "b": [{"z": 1}] * 10}), 6)
        res2 = harness.run_threads(lambda: m.capture(s.load, {"a": "1", "b": [{"z": "1.5"}]}), 6)
        out.append((res, res2))
    return out


# --- attributes whose value changes without any dict mutation (properties, __getattribute__)
# A cached native plan cannot observe these through dict watchers; the original re-reads the
# attribute on every call.

_FLAG = {"v": False}


def sc_dynamic_field_properties(m):
    class DynInt(m.fields.Int):
        @property
        def allow_none(self):
            return _FLAG["v"]

        @allow_none.setter
        def allow_none(self, value):
            pass

        @property
        def data_key(self):
            return "K" if _FLAG["v"] else None

        @data_key.setter
        def data_key(self, value):
            pass

        @property
        def required(self):
            return not _FLAG["v"]

        @required.setter
        def required(self, value):
            pass

    class S(m.Schema):
        a = DynInt()
        b = m.fields.Str()

    s = S()
    out = []
    for flag in (False, True, False, True):
        _FLAG["v"] = flag
        out.append((flag, m.capture(s.load, {"a": None, "K": None}), m.capture(s.load, {}),
                    m.capture(s.dump, {"a": 1}), m.capture(s.validate, {"a": None})))
    _FLAG["v"] = False
    return out


def sc_dynamic_schema_properties(m):
    class S(m.Schema):
        a = m.fields.Int()

        @property
        def unknown(self):
            return m.INCLUDE if _FLAG["v"] else m.RAISE

        @unknown.setter
        def unknown(self, value):
            pass

        @property
        def many(self):
            return _FLAG["v"]

        @many.setter
        def many(self, value):
            pass

    s = S()
    out = []
    for flag in (False, True, False):
        _FLAG["v"] = flag
        inp = [{"a": 1, "z": 2}] if flag else {"a": 1, "z": 2}
        out.append((flag, m.capture(s.load, inp), m.capture(s.dump, inp)))
    _FLAG["v"] = False
    return out


def sc_getattribute_override_on_field_and_schema(m):
    calls = []

    class LoudInt(m.fields.Int):
        def __getattribute__(self, name):
            if name in ("data_key", "attribute", "load_default", "dump_default", "validators", "allow_none"):
                calls.append(name)
                if name == "data_key" and _FLAG["v"]:
                    return "LOUD"
            return super().__getattribute__(name)

    class S(m.Schema):
        a = LoudInt()

        def __getattribute__(self, name):
            if name in ("many", "unknown", "partial"):
                calls.append("schema." + name)
            return super().__getattribute__(name)

    s = S()
    out = []
    for flag in (False, True, False):
        _FLAG["v"] = flag
        out.append((flag, m.capture(s.load, {"a": 1, "LOUD": 2}), m.capture(s.dump, {"a": 1})))
    _FLAG["v"] = False
    out.append(sorted(set(calls)))
    return out


def sc_dynamic_validator_properties(m):
    class DynRange(m.validate.Range):
        @property
        def min(self):
            return 5 if _FLAG["v"] else 0

        @min.setter
        def min(self, value):
            pass

    class DynOneOf(m.validate.OneOf):
        @property
        def choices(self):
            return ["x"] if _FLAG["v"] else ["y"]

        @choices.setter
        def choices(self, value):
            pass

        @property
        def error(self):
            return "E1 {input}" if _FLAG["v"] else "E2 {input}"

        @error.setter
        def error(self, value):
            pass

    class SubLength(m.validate.Length):
        def __getattribute__(self, name):
            if name == "max" and _FLAG["v"]:
                return 1
            return super().__getattribute__(name)

    class S(m.Schema):
        a = m.fields.Int(validate=DynRange(min=0))
        b = m.fields.Str(validate=DynOneOf(["y"]))
        c = m.fields.List(m.fields.Int(), validate=SubLength(max=3))

    s = S()
    out = []
    for flag in (False, True, False):
        _FLAG["v"] = flag
        out.append((flag, m.capture(s.load, {"a": 3, "b": "x", "c": [1, 2]}), m.capture(s.validate, {"a": 3, "b": "y", "c": [1, 2]})))
    _FLAG["v"] = False
    return out


def sc_mutate_validator_state_between_calls(m):
    r = m.validate.Range(min=0, max=10)
    o = m.validate.OneOf(["a", "b"])
    rg = m.validate.Regexp(r"^a")
    ln = m.validate.Length(max=2)

    class S(m.Schema):
        n = m.fields.Int(validate=[r])
        s = m.fields.Str(validate=[o, rg])
        l = m.fields.List(m.fields.Int(), validate=ln)

    s = S()
    out = [m.capture(s.load, {"n": 11, "s": "c", "l": [1, 2, 3]})]
    r.max = 20
    r.max_inclusive = False
    o.choices = ["c"]
    o.choices_text = "c-only"
    rg.regex = __import__("re").compile("^c")
    ln.max = 5
    ln.error = "custom {max}"
    out.append(m.capture(s.load, {"n": 11, "s": "c", "l": [1, 2, 3]}))
    out.append(m.capture(s.load, {"n": 20, "s": "d", "l": [1] * 6}))
    S._declared_fields["n"].validators.append(m.validate.Equal(3))
    s.fields["n"].validators.append(m.validate.Equal(4))
    out.append(m.capture(s.load, {"n": 5}))
    out.append(m.capture(S().load, {"n": 5}))
    return out


test_scenario = harness.collect(globals())
