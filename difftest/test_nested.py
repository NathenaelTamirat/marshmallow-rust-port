"""Nested / Pluck / List / Tuple / Dict composition, valid_data propagation, nesting
via class, instance, registry string, lambda, dict and self reference."""

from __future__ import annotations

import harness
import values as V


def _child(m):
    class Child(m.Schema):
        id = m.fields.Int(required=True)
        name = m.fields.Str(validate=m.validate.Length(max=3))
        tag = m.fields.Str(data_key="TAG")

    return Child


def sc_nested_variants(m):
    Child = _child(m)

    class NestedTargetByName(m.Schema):
        id = m.fields.Int(required=True)

    class P(m.Schema):
        by_class = m.fields.Nested(Child)
        by_instance = m.fields.Nested(Child(only=("id", "name")))
        by_instance_many = m.fields.Nested(Child(many=True))
        by_name = m.fields.Nested("NestedTargetByName")
        by_lambda = m.fields.Nested(lambda: Child(exclude=("tag",)))
        by_lambda_cls = m.fields.Nested(lambda: Child)
        by_dict = m.fields.Nested({"q": m.fields.Int(), "r": m.fields.Str()})
        many = m.fields.Nested(Child, many=True)
        nested_only = m.fields.Nested(Child, only=("id",))
        nested_exclude = m.fields.Nested(Child, exclude=("name",))
        allow_none = m.fields.Nested(Child, allow_none=True)
        required = m.fields.Nested(Child, required=True)
        load_default = m.fields.Nested(Child, load_default=lambda: {"id": 0})
        dump_default = m.fields.Nested(Child, dump_default={"id": -1})

    c = {"id": 1, "name": "abc", "tag": "t"}
    bad = {"id": "x", "name": "toolong", "TAG": 5}
    good_load = {"id": 1, "name": "abc", "TAG": "t"}
    p = P()
    keys = [k for k in P._declared_fields]
    res = [
        p.dump({k: (c if "many" not in k else [c, c]) for k in keys}),
        p.dump({"allow_none": None, "by_class": None, "many": None}),
        m.capture(p.load, {k: (good_load if "many" not in k else [good_load]) for k in keys if k != "by_dict"}
                  | {"by_dict": {"q": 1, "r": "s"}}),
        m.capture(p.load, {k: (good_load if "many" not in k else [good_load]) for k in keys if k != "by_dict"}
                  | {"by_dict": {"q": 1, "r": "s"}}, unknown=m.EXCLUDE),
        m.capture(p.load, {k: (bad if "many" not in k else [bad, good_load, bad]) for k in keys}),
        m.capture(p.load, {"required": None, "allow_none": None, "by_class": None}),
        m.capture(p.load, {"required": "str", "many": {"id": 1}, "by_class": [good_load], "by_dict": 5}),
        m.capture(p.load, {"required": good_load, "many": "abc"}),
        m.capture(p.load, {"required": good_load, "many": [1, None, "s"]}),
        m.capture(p.load, {"required": good_load, "many": {"a": 1}}),
        m.capture(p.load, {"required": good_load, "many": (good_load,)}),
        m.capture(p.load, {"required": good_load, "many": [good_load], "by_instance_many": good_load}),
        type(p.fields["by_class"].schema).__name__,
        p.fields["by_instance"].schema.only and sorted(p.fields["by_instance"].schema.only),
        p.fields["by_dict"].schema.__class__.__name__,
        p.fields["by_instance"].schema is not P._declared_fields["by_instance"].nested,
    ]
    return res


def sc_nested_bad_targets(m):
    def bad(target):
        f = m.fields.Nested(target)
        S = m.Schema.from_dict({"x": f})
        return S().dump({"x": {"a": 1}})

    return [m.capture(bad, 123), m.capture(bad, lambda: 5), m.capture(bad, object), m.capture(bad, b"Nope"),
            m.capture(bad, "NoSuchSchemaXYZ")]


def sc_self_reference(m):
    class Node(m.Schema):
        val = m.fields.Int()
        children = m.fields.List(m.fields.Nested(lambda: Node()))
        parent = m.fields.Nested(lambda: Node(exclude=("parent", "children")), allow_none=True)
        kids2 = m.fields.Nested(lambda: Node, many=True, only=("val",))

    tree = {"val": 1, "children": [{"val": 2, "children": [{"val": 3, "children": []}]}],
            "parent": {"val": 0, "parent": {"val": -1}}, "kids2": [{"val": 7, "children": []}]}
    return [
        Node().dump(tree),
        m.capture(Node().load, tree, unknown=m.EXCLUDE),
        m.capture(Node().load, tree),
        Node().load({"val": 1, "children": [{"val": 2, "children": []}], "parent": {"val": 0}}),
        m.capture(Node().load, {"children": [{"val": "x", "children": [{"val": "y"}]}], "parent": None}),
    ]


def sc_pluck(m):
    class Child(m.Schema):
        id = m.fields.Int(data_key="ID")
        name = m.fields.Str()

    class P(m.Schema):
        one = m.fields.Pluck(Child, "id")
        many = m.fields.Pluck(Child, "name", many=True)
        by_name = m.fields.Pluck("PluckTarget", "v")
        none_ok = m.fields.Pluck(Child, "id", allow_none=True)

    class PluckTarget(m.Schema):
        v = m.fields.Int()

    s = P()
    return [
        s.dump({"one": {"id": 1}, "many": [{"name": "a"}, {"name": "b"}], "by_name": {"v": 3}, "none_ok": None}),
        s.load({"one": 1, "many": ["a", "b"], "by_name": 3, "none_ok": None}),
        m.capture(s.load, {"one": "x", "many": ["a", 1], "by_name": "q"}),
        m.capture(s.load, {"many": "notalist"}),
        m.capture(s.load, {"one": None}),
        m.capture(s.dump, {"one": {}}),
        m.capture(s.dump, {"many": None}),
        m.capture(lambda: m.Schema.from_dict({"p": m.fields.Pluck(Child, "nope")})().dump({"p": {}})),
        s.fields["one"]._field_data_key,
    ]


def sc_list_valid_data(m):
    class C(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

    class S(m.Schema):
        li = m.fields.List(m.fields.Int())
        ln = m.fields.List(m.fields.Nested(C))
        ll = m.fields.List(m.fields.List(m.fields.Int()))
        lo = m.fields.List(m.fields.Int(validate=m.validate.Range(0, 5)), validate=m.validate.Length(max=3))
        ldn = m.fields.List(m.fields.Int(allow_none=True))
        nested_many = m.fields.Nested(C, many=True)

    data = {
        "li": [1, "x", 3, None],
        "ln": [{"a": 1, "b": "x"}, {"a": "y"}, "notdict", {"a": 4}],
        "ll": [[1, "a"], "b", [3]],
        "lo": [1, 9, 2, 8],
        "ldn": [None, "q"],
        "nested_many": [{"a": 1, "b": "x"}, {"a": "y"}, 5],
    }
    s = S()
    return [
        m.capture(s.load, data),
        m.capture(s.load, data, partial=True),
        m.capture(S(many=True).load, [data, {"li": [1]}]),
        s.dump({"li": [1, 2.5, "3"], "ln": [{"a": 1}], "ll": [[1, 2]], "lo": (1, 2), "nested_many": ({"a": 1},)}),
        m.capture(s.dump, {"li": 5}),
        m.capture(s.dump, {"li": None, "ln": None}),
        m.capture(s.dump, {"li": "123"}),
        m.capture(s.dump, {"li": {1, 2}}),
    ]


def sc_tuple(m):
    class S(m.Schema):
        t = m.fields.Tuple((m.fields.Int(), m.fields.Str(), m.fields.Nested({"x": m.fields.Int()})))

    s = S()
    return [
        s.dump({"t": (1, "a", {"x": 2})}),
        s.dump({"t": [1, 2, {"x": 3}]}),
        m.capture(s.dump, {"t": (1, 2)}),
        m.capture(s.dump, {"t": (1, 2, {}, 4)}),
        s.load({"t": [1, "a", {"x": 2}]}),
        m.capture(s.load, {"t": ["x", 5, {"x": "y"}]}),
        m.capture(s.load, {"t": [1, "a"]}),
        m.capture(s.load, {"t": "abc"}),
        m.capture(s.load, {"t": {1, 2, 3}}),
        m.capture(s.load, {"t": None}),
        m.capture(s.load, {"t": (1, "a", {"x": 1})}),
    ]


def sc_dict_valid_data(m):
    class C(m.Schema):
        a = m.fields.Int()

    class S(m.Schema):
        d = m.fields.Dict(keys=m.fields.Str(validate=m.validate.Length(max=2)), values=m.fields.Nested(C))
        dv = m.fields.Dict(values=m.fields.List(m.fields.Int()))
        dk = m.fields.Dict(keys=m.fields.Int())
        plain = m.fields.Dict()

    data = {
        "d": {"ok": {"a": 1}, "toolong": {"a": 2}, "x": {"a": "bad"}, "zz": "notdict"},
        "dv": {"a": [1, "x"], "b": "y", "c": [3]},
        "dk": {"1": "a", "x": "b", 2: "c"},
        "plain": {"k": [1], 1: 2},
    }
    s = S()
    return [
        m.capture(s.load, data),
        s.dump({"d": {"k": {"a": 1}}, "dv": {"a": [1, "2"]}, "dk": {1: "a", 2.5: "b"}, "plain": {"x": 1}}),
        m.capture(s.dump, {"dk": {"x": 1}}),
        m.capture(s.load, {"plain": [("a", 1)]}),
        m.capture(s.load, {"plain": V.MyMapping({"a": 1})}),
        m.capture(s.load, {"d": V.MyMapping({"ok": {"a": 1}})}),
        m.capture(s.dump, {"plain": V.MyMapping({"a": 1})}),
        m.capture(s.dump, {"plain": [("a", 1)]}),
        m.capture(s.dump, {"d": None}),
    ]


def sc_nested_unknown_partial_propagation(m):
    class Leaf(m.Schema):
        x = m.fields.Int(required=True)
        y = m.fields.Int(required=True)

    class Mid(m.Schema):
        leaf = m.fields.Nested(Leaf, required=True)
        leaves = m.fields.List(m.fields.Nested(Leaf))
        z = m.fields.Int(required=True)

    class Top(m.Schema):
        mid = m.fields.Nested(Mid, required=True, unknown=m.INCLUDE)
        mid_ex = m.fields.Nested(Mid, unknown=m.EXCLUDE)

    payload = {"mid": {"leaf": {"x": 1, "extra": 1}, "leaves": [{"y": 1}], "extra": 2},
               "mid_ex": {"leaf": {}, "extra": 3}, "top_extra": 4}
    res = []
    for partial in (None, True, ("mid",), ("mid.z", "mid.leaf.y"), ("mid.leaves.x", "mid_ex.leaf"),
                    ("mid.leaf", "mid.leaves", "mid.z", "mid_ex.z", "mid_ex.leaf.x", "mid_ex.leaf.y")):
        for unknown in (None, m.INCLUDE, m.EXCLUDE):
            res.append((repr(partial), unknown, m.capture(Top().load, payload, partial=partial, unknown=unknown)))
    return res


def sc_nested_only_exclude_intersections(m):
    class C(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()
        c = m.fields.Int()

    class S(m.Schema):
        n = m.fields.Nested(C(only=("a", "b")), only=("b", "c"))
        n2 = m.fields.Nested(C(exclude=("a",)), exclude=("b",))
        n3 = m.fields.Nested(C, only=("a", "b"))
        ln = m.fields.List(m.fields.Nested(C, only=("a", "b")))
        dn = m.fields.Dict(values=m.fields.Nested(C, exclude=("c",)))

    d = {"a": 1, "b": 2, "c": 3}
    data = {"n": d, "n2": d, "n3": d, "ln": [d], "dn": {"k": d}}
    res = []
    for kw in ({}, {"only": ("n3.a", "ln.b", "dn.a", "n")}, {"exclude": ("n3.b", "ln.a", "dn.b", "n.b")},
               {"only": ("n.c",)}, {"only": ("n2.c",)}):
        def run(kw=kw):
            s = S(**kw)
            return s.dump(data), m.capture(s.load, data, unknown=m.INCLUDE)

        res.append((repr(kw), m.capture(run)))
    return res


def sc_nested_dump_only_load_only_dotted(m):
    class C(m.Schema):
        a = m.fields.Int()
        b = m.fields.Int()

    class S(m.Schema):
        c = m.fields.Nested(C)
        cs = m.fields.Nested(C, many=True)
        lc = m.fields.List(m.fields.Nested(C))

    data = {"c": {"a": 1, "b": 2}, "cs": [{"a": 1, "b": 2}], "lc": [{"a": 3, "b": 4}]}
    s = S(load_only=("c.a", "cs.b", "lc.a"), dump_only=("c.b", "cs.a", "lc.b"))
    return [s.dump(data), m.capture(s.load, data), m.capture(s.load, data, unknown=m.EXCLUDE)]


def sc_nested_schema_instance_many_override(m):
    class C(m.Schema):
        a = m.fields.Int()

    class S(m.Schema):
        n_inst_many = m.fields.Nested(C(many=True))
        n_inst_many_false = m.fields.Nested(C(many=True), many=False)
        n_cls_many_false = m.fields.Nested(C, many=False)

    s = S()
    return [
        m.capture(s.dump, {"n_inst_many": [{"a": 1}], "n_inst_many_false": [{"a": 2}], "n_cls_many_false": {"a": 3}}),
        m.capture(s.load, {"n_inst_many": [{"a": 1}], "n_inst_many_false": [{"a": 2}], "n_cls_many_false": {"a": 3}}),
        m.capture(s.load, {"n_inst_many_false": {"a": 2}}),
    ]


test_scenario = harness.collect(globals())
