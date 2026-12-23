"""Re-entrancy and mutation *during* a dump/load: user hooks/fields/validators that call
back into the same schema instance, or that mutate the schema, its fields, hooks or the input
while the (native) engine is executing. These must behave exactly like the original and must
never crash. Each scenario runs in isolated child processes (a native crash is reported as a
mismatch instead of killing the session)."""

from __future__ import annotations

import pytest

import harness


def iso_reentrant_dump_from_post_dump(m):
    class S(m.Schema):
        a = m.fields.Int()
        depth = 0

        @m.post_dump
        def again(self, data, **kw):
            if type(self).depth < 3:
                type(self).depth += 1
                data["inner"] = self.dump({"a": data["a"] + 1})
            return data

    return [m.capture(S().dump, {"a": 1})]


def iso_reentrant_load_from_validator(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

        depth = 0

        @m.validates("a")
        def v(self, value, **kw):
            # bounded re-entrancy (unbounded recursion would only measure the recursion budget,
            # a documented difference -- see KNOWN_GAPS.md)
            if type(self).depth < 3:
                type(self).depth += 1
                m.rec("inner", type(self).depth, m.capture(self.load, {"a": 5, "b": "x"}))

    return [m.capture(S().load, {"a": 1, "b": 2})]


def iso_mutate_fields_in_pre_load(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()
        c = m.fields.Int()

        @m.pre_load
        def drop(self, data, **kw):
            self.load_fields.pop("b", None)
            self.fields["c"] = m.fields.Str()
            self.fields["c"]._bind_to_schema("c", self)
            return data

    s = S()
    return [m.capture(s.load, {"a": 1, "b": "x", "c": 3}), m.capture(s.load, {"a": 1, "b": "x", "c": 3}),
            sorted(s.load_fields), m.capture(s.dump, {"a": 1, "b": 2, "c": 3})]


def iso_mutate_dump_fields_in_pre_dump(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

        @m.pre_dump
        def change(self, obj, **kw):
            self.dump_fields = {"b": self.dump_fields["b"]}
            return obj

    s = S()
    return [m.capture(s.dump, {"a": 1, "b": 2}), m.capture(s.dump, {"a": 1, "b": 2})]


def iso_mutate_hooks_during_load(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.pre_load
        def p1(self, data, **kw):
            m.rec("p1")
            type(self)._hooks.clear()
            return data

        @m.post_load
        def p2(self, data, **kw):
            m.rec("p2 (should it run?)")
            return data

    s = S()
    return [m.capture(s.load, {"a": 1}), m.capture(s.load, {"a": 1})]


def iso_mutate_input_during_load(m):
    class S(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()
        c = m.fields.List(m.fields.Int())

        @m.validates("a")
        def v(self, value, data_key, **kw):
            return None

    class Mutating(m.fields.Int):
        def _deserialize(self, value, attr, data, **kw):
            data.pop("b", None)
            if isinstance(data.get("c"), list):
                data["c"].clear()
            data["new"] = 1
            return super()._deserialize(value, attr, data, **kw)

    class T(m.Schema):
        a = Mutating()
        b = m.fields.Int()
        c = m.fields.List(m.fields.Int())

    d = {"a": 1, "b": 2, "c": [1, 2, 3]}
    return [m.capture(T(unknown=m.INCLUDE).load, d), d, m.capture(T().load, {"a": 1, "b": 2, "c": [4]})]


def iso_mutate_field_attrs_during_dump(m):
    class Flip(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            parent = self.parent
            parent.fields["b"].data_key = "B2"
            parent.fields["b"].dump_default = 99
            return super()._serialize(value, attr, obj, **kw)

    class S(m.Schema):
        a = Flip()
        b = m.fields.Int()

    s = S()
    return [m.capture(s.dump, {"a": 1}), m.capture(s.dump, {"a": 1})]


def iso_delete_schema_class_attr_mid_call(m):
    class S(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def kill(self, data, **kw):
            type(self).error_messages = {"unknown": "zapped"}
            type(self).opts.unknown = m.RAISE
            return data

    s = S()
    return [m.capture(s.load, {"a": 1, "zz": 1}), m.capture(s.load, {"a": 1, "zz": 1}), m.capture(S().load, {"a": 1, "zz": 1})]


def iso_gc_during_load(m):
    import gc

    class S(m.Schema):
        a = m.fields.Int()
        n = m.fields.Nested(lambda: S(), allow_none=True)

        @m.post_load
        def collect(self, data, **kw):
            gc.collect()
            return data

    out = []
    for _ in range(50):
        out.append(m.capture(S().load, {"a": 1, "n": {"a": 2, "n": None}}))
    return [out[0], len(out)]


# --- mutation of a container field while that container is being iterated ----------------
# The original re-reads ``self.inner`` / ``self.value_field`` / ``self.key_field`` and the
# Nested schema on every item, so a swap made while item i is processed affects item i+1.


def iso_swap_list_inner_mid_dump(m):
    class Swap(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            self.parent.inner = m.fields.Str()
            self.parent.inner._bind_to_schema(attr, self.parent)
            return super()._serialize(value, attr, obj, **kw)

    class S(m.Schema):
        xs = m.fields.List(Swap())

    s = S()
    return [m.capture(s.dump, {"xs": [1, 2, 3]}), m.capture(s.dump, {"xs": [4, 5]})]


def iso_swap_list_inner_mid_load(m):
    class Swap(m.fields.Int):
        def _deserialize(self, value, attr, data, **kw):
            self.parent.inner = m.fields.Str()
            self.parent.inner._bind_to_schema(attr, self.parent)
            return super()._deserialize(value, attr, data, **kw)

    class S(m.Schema):
        xs = m.fields.List(Swap())

    s = S()
    return [m.capture(s.load, {"xs": ["1", "2", 3]}), m.capture(s.load, {"xs": ["4", 5]})]


def iso_swap_dict_value_field_mid_dump_and_load(m):
    class SwapOut(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            self.parent.value_field = m.fields.Str()
            return super()._serialize(value, attr, obj, **kw)

    class SwapIn(m.fields.Int):
        def _deserialize(self, value, attr, data, **kw):
            self.parent.value_field = m.fields.Str()
            return super()._deserialize(value, attr, data, **kw)

    class S(m.Schema):
        d = m.fields.Dict(keys=m.fields.Str(), values=SwapOut())

    class L(m.Schema):
        d = m.fields.Dict(keys=m.fields.Str(), values=SwapIn())

    return [
        m.capture(S().dump, {"d": {"a": 1, "b": 2, "c": 3}}),
        m.capture(L().load, {"d": {"a": "1", "b": "2", "c": 3}}),
    ]


def iso_swap_dict_key_field_mid_load(m):
    class SwapKey(m.fields.Str):
        def _deserialize(self, value, attr, data, **kw):
            self.parent.key_field = m.fields.Int()
            return super()._deserialize(value, attr, data, **kw)

    class L(m.Schema):
        d = m.fields.Dict(keys=SwapKey(), values=m.fields.Raw())

    return [m.capture(L().load, {"d": {"1": 1, "2": 2, "x": 3}})]


def iso_swap_tuple_fields_mid_dump(m):
    class Swap(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            self.parent.tuple_fields = [m.fields.Str(), m.fields.Str(), m.fields.Str()]
            return super()._serialize(value, attr, obj, **kw)

    class S(m.Schema):
        t = m.fields.Tuple((Swap(), m.fields.Int(), m.fields.Int()))

    return [m.capture(S().dump, {"t": (1, 2, 3)})]


def iso_swap_nested_schema_fields_mid_many(m):
    class Child(m.Schema):
        a = m.fields.Int()

        @m.post_load
        def change(self, data, **kw):
            self.fields["a"] = m.fields.Str()
            self.fields["a"]._bind_to_schema("a", self)
            self.load_fields["a"] = self.fields["a"]
            return data

    class P(m.Schema):
        kids = m.fields.List(m.fields.Nested(Child))
        many = m.fields.Nested(Child, many=True)

    return [
        m.capture(P().load, {"kids": [{"a": 1}, {"a": 2}], "many": [{"a": 3}, {"a": 4}]}),
    ]


def iso_mutate_list_while_dumping(m):
    class Grow(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            lst = obj["xs"]
            if len(lst) < 6:
                lst.append(len(lst) * 10)
            return super()._serialize(value, attr, obj, **kw)

    class S(m.Schema):
        xs = m.fields.List(Grow())

    obj = {"xs": [1, 2]}
    return [m.capture(S().dump, obj), obj]


def iso_mutate_dict_while_dumping(m):
    class Pop(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            d = obj["d"]
            if "c" in d:
                del d["c"]
                d["z"] = 26
            return super()._serialize(value, attr, obj, **kw)

    class S(m.Schema):
        d = m.fields.Dict(keys=m.fields.Str(), values=Pop())

    obj = {"d": {"a": 1, "b": 2, "c": 3}}
    return [m.capture(S().dump, obj), obj]


def _swap_keys_same_size(m, which):
    # While field "a" runs, the field mapping the loop iterates loses one key and gains
    # another, so its size is unchanged. CPython's dict iterator then either continues over
    # the new layout or raises "dictionary keys changed during iteration".
    class Swap(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            self._swap()
            return super()._serialize(value, attr, obj, **kw)

        def _deserialize(self, value, attr, data, **kw):
            self._swap()
            return super()._deserialize(value, attr, data, **kw)

        def _swap(self):
            mapping = self.parent.dump_fields if which == "dump" else self.parent.load_fields
            if "z" not in mapping:
                del mapping[self.victim]
                f = m.fields.Int()
                f._bind_to_schema("z", self.parent)
                mapping["z"] = f

    class S(m.Schema):
        a = Swap()
        b = m.fields.Int()
        c = m.fields.Int()

    out = []
    for victim in ("a", "b", "c"):
        s = S()
        (s.dump_fields if which == "dump" else s.load_fields)["a"].victim = victim
        if which == "dump":
            out.append(m.capture(s.dump, {"a": 1, "b": 2, "c": 3, "z": 26}))
        else:
            out.append(m.capture(s.load, {"a": 1, "b": 2, "c": 3, "z": 26}))
    return out


def iso_same_size_key_swap_in_dump_fields(m):
    return _swap_keys_same_size(m, "dump")


def iso_same_size_key_swap_in_load_fields(m):
    return _swap_keys_same_size(m, "load")


def iso_same_size_key_swap_in_input_dict(m):
    # Dict field over an input dict: the first value's field deletes a key and adds another.
    class Swap(m.fields.Int):
        def _serialize(self, value, attr, obj, **kw):
            d = obj["d"]
            if "z" not in d:
                del d[self.victim]
                d["z"] = 26
            return super()._serialize(value, attr, obj, **kw)

        def _deserialize(self, value, attr, data, **kw):
            d = data
            if "z" not in d:
                del d[self.victim]
                d["z"] = 26
            return super()._deserialize(value, attr, data, **kw)

    out = []
    for victim in ("a", "b", "c"):
        f = Swap()
        f.victim = victim

        class S(m.Schema):
            d = m.fields.Dict(keys=m.fields.Str(), values=f)

        out.append(m.capture(S().dump, {"d": {"a": 1, "b": 2, "c": 3}}))
        g = Swap()
        g.victim = victim

        class L(m.Schema):
            d = m.fields.Dict(keys=m.fields.Str(), values=g)

        data = {"a": "1", "b": "2", "c": "3"}
        out.append([m.capture(L().load, {"d": data}), dict(data)])
    return out


_FUNCS = [n for n in list(globals()) if n.startswith("iso_")]


@pytest.mark.parametrize("func", _FUNCS)
def test_reentrancy_isolated(func):
    harness.compare_isolated("test_reentrancy", func)
