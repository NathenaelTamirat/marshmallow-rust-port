"""API-surface parity: every module, class, function, signature, docstring, MRO,
public class attribute and module constant of the port must equal the original's.

Also: a few behaviours whose reference code has no executable lines of its own
(abstract methods, docstring-only defaults, exception classes, field classes that only
inherit) get explicit scenarios here so the parity matrix can cite them.

Private (underscore) names are not part of the compared surface. They are not hidden either:
``test_private_name_differences_are_only_native_plumbing`` writes every port-only / ref-only
private name to TEST_LOGS/api_private_name_differences.json and fails if the port is missing
any private name the original has (subclasses may rely on those).
"""

from __future__ import annotations

import inspect
import json
import types
from pathlib import Path

import harness

_MODULES = (
    "",
    ".fields",
    ".validate",
    ".utils",
    ".class_registry",
    ".error_store",
    ".exceptions",
    ".orderedset",
    ".decorators",
    ".constants",
    ".types",
    ".schema",
    ".experimental",
    ".experimental.context",
)


def _norm(m, s: str) -> str:
    return s.replace(m.pkg_name, "marshmallow")


def _stable_repr(val) -> str:
    """repr() with set/frozenset members sorted: their iteration order depends on
    str hash randomisation, so a plain repr differs between processes and runs."""
    if isinstance(val, (set, frozenset)):
        inner = ", ".join(sorted(_stable_repr(v) for v in val))
        return f"{type(val).__name__}({{{inner}}})"
    if isinstance(val, tuple) and type(val) is tuple:
        items = [_stable_repr(v) for v in val]
        return "(" + ", ".join(items) + ("," if len(items) == 1 else "") + ")"
    if type(val) is list:
        return "[" + ", ".join(_stable_repr(v) for v in val) + "]"
    if type(val) is dict:
        return "{" + ", ".join(f"{_stable_repr(k)}: {_stable_repr(v)}" for k, v in val.items()) + "}"
    return repr(val)


def _sig(m, obj):
    try:
        return _norm(m, str(inspect.signature(obj)))
    except (TypeError, ValueError):
        return "<no signature>"


def _mod(m, suffix):
    import sys

    return sys.modules[m.pkg_name + suffix]


def _class_surface(m, cls):
    out = {
        "mro": [_norm(m, f"{c.__module__}.{c.__qualname__}") for c in cls.__mro__],
        "doc": inspect.getdoc(cls),
        "sig": _sig(m, cls),
        "abstract": sorted(getattr(cls, "__abstractmethods__", ())),
        "members": {},
    }
    for name, val in sorted(vars(cls).items()):
        if name.startswith("_") and not (name.startswith("__") and name.endswith("__")):
            continue
        if name in ("__dict__", "__weakref__", "__module__", "__doc__", "__slots__", "__parameters__",
                    "__orig_bases__", "__abstractmethods__", "_abc_impl", "__annotations__",
                    "__static_attributes__", "__firstlineno__", "__type_params__"):
            continue
        if isinstance(val, (staticmethod, classmethod)):
            fn = val.__func__
            out["members"][name] = (type(val).__name__, _sig(m, fn), inspect.getdoc(fn))
        elif isinstance(val, property):
            out["members"][name] = ("property", inspect.getdoc(val))
        elif callable(val):
            out["members"][name] = ("function", _sig(m, val), inspect.getdoc(val))
        else:
            out["members"][name] = ("value", _norm(m, _stable_repr(val)))
    return out


def sc_api_surface(m):
    surface = {}
    for suffix in _MODULES:
        mod = _mod(m, suffix)
        entry = {"doc": inspect.getdoc(mod), "all": sorted(getattr(mod, "__all__", []) or []), "names": {}}
        for name in sorted(dir(mod)):
            if name.startswith("_"):
                continue
            val = getattr(mod, name)
            if isinstance(val, types.ModuleType):
                entry["names"][name] = ("module", _norm(m, val.__name__))
            elif inspect.isclass(val):
                home = _norm(m, val.__module__)
                if home.startswith("marshmallow") and home == "marshmallow" + suffix:
                    entry["names"][name] = ("class", _class_surface(m, val))
                else:
                    entry["names"][name] = ("class-ref", home + "." + val.__qualname__)
            elif callable(val):
                entry["names"][name] = ("callable", _norm(m, getattr(val, "__module__", "") or ""), _sig(m, val),
                                        inspect.getdoc(val))
            else:
                entry["names"][name] = ("value", type(val).__name__, _norm(m, _stable_repr(val)))
        surface["marshmallow" + suffix] = entry
    return surface


def sc_runtime_attributes(m):
    # Runtime attributes listed by the inventory: OrderedSet.__hash__ is None (unhashable),
    # Schema.opts is a class-level SchemaOpts built by the metaclass.
    S = m.Schema
    return [
        m.orderedset.OrderedSet.__hash__ is None,
        m.capture(hash, m.orderedset.OrderedSet([1])),
        type(S.opts).__name__,
        sorted(k for k in vars(S.opts) if not k.startswith("_")),
        {k: _norm(m, _stable_repr(v)) for k, v in sorted(vars(S.opts).items())},
    ]


def sc_exception_hierarchy(m):
    ex = m.exceptions
    out = []
    for name in sorted(n for n in dir(ex) if inspect.isclass(getattr(ex, n)) and issubclass(getattr(ex, n), BaseException)):
        cls = getattr(ex, name)
        out.append((name, [c.__name__ for c in cls.__mro__], issubclass(cls, TypeError), issubclass(cls, ValueError)))
    # StringNotCollectionError is both a MarshmallowError and a TypeError
    out.append(m.capture(lambda: m.fields.List(m.fields.Str()).deserialize("abc")))
    out.append(m.capture(lambda: m.Schema.from_dict({"a": m.fields.Int()})(only="a")))
    out.append(m.capture(lambda: m.fields.Nested(m.Schema, only="abc")))
    # _FieldInstanceResolutionError: a non-field passed where a Field is required
    out.append(m.capture(lambda: m.fields.List(int)))
    out.append(m.capture(lambda: m.fields.Tuple((int,))))
    out.append(m.capture(lambda: m.fields.Dict(keys=str)))
    out.append(m.capture(lambda: m.fields.Dict(values=object())))
    return out


def sc_handle_error_kwargs(m):
    class S(m.Schema):
        a = m.fields.Int()

        def handle_error(self, error, data, **kw):
            m.rec("handle_error", error.messages, data, sorted(kw.items()))

    class Raising(m.Schema):
        a = m.fields.Int()

        def handle_error(self, error, data, **kw):
            raise RuntimeError(f"custom {sorted(kw)}")

    class Default(m.Schema):  # default handle_error is a no-op docstring-only method
        a = m.fields.Int()

    return [
        m.capture(S().load, {"a": "x"}),
        m.capture(S().load, {"a": "x"}, partial=True),
        m.capture(S().load, [{"a": "x"}], many=True, partial=("a",)),
        m.capture(S().load, {"a": "x"}, unknown=m.INCLUDE),
        m.capture(S().validate, {"a": "x"}),
        m.capture(Raising().load, {"a": "x"}),
        m.capture(Default().load, {"a": "x"}),
        m.capture(Default().handle_error, m.ValidationError("e"), {}, many=False),
    ]


def sc_raw_passthrough(m):
    class S(m.Schema):
        r = m.fields.Raw()
        rn = m.fields.Raw(allow_none=True)

    objs = [1, "s", None, [1, {"x": object.__name__}], {"k": (1, 2)}, 1.5, b"b", {1, 2}]
    out = []
    for o in objs:
        out.append(m.capture(S().dump, {"r": o, "rn": o}))
        out.append(m.capture(S().load, {"r": o, "rn": o}))
    sentinel = object()
    dumped = S().dump({"r": sentinel})
    loaded = S().load({"r": sentinel})
    out.append((dumped["r"] is sentinel, loaded["r"] is sentinel))  # identity, not copy
    return out


def sc_get_class_all_single(m):
    reg = m.class_registry

    class OnlyOnceRegisteredZ9(m.Schema):
        pass

    return [
        reg.get_class("OnlyOnceRegisteredZ9", all=True) is OnlyOnceRegisteredZ9,
        reg.get_class("OnlyOnceRegisteredZ9") is OnlyOnceRegisteredZ9,
        m.capture(reg.get_class, "NeverRegisteredZ9", all=True),
    ]


def sc_temporal_custom_format(m):
    # _TemporalField._make_object_from_format is abstract; each subclass's strptime path.
    out = []
    for fld, fmt, good, bad in [
        (m.fields.DateTime, "%d/%m/%Y %H:%M", "01/02/2020 03:04", "2020-01-02"),
        (m.fields.NaiveDateTime, "%Y%m%d%H%M%S", "20200102030405", "x"),
        (m.fields.AwareDateTime, "%Y-%m-%d %H:%M %z", "2020-01-02 03:04 +0130", "2020-01-02 03:04"),
        (m.fields.Date, "%d.%m.%Y", "02.01.2020", "2020-01-02"),
        (m.fields.Time, "%H-%M-%S", "03-04-05", "03:04:05"),
        (m.fields.Date, "%A %d %B %Y", "Thursday 02 January 2020", "Thu 02 Jan 2020"),
    ]:
        f = fld(format=fmt)
        out.append((fld.__name__, m.capture(f.deserialize, good), m.capture(f.deserialize, bad)))
    return out


test_scenario = harness.collect(globals())


def _private_names(mod):
    return {n for n in dir(mod) if n.startswith("_") and not (n.startswith("__") and n.endswith("__"))}


def test_private_name_differences_are_only_native_plumbing():
    import sys

    ref = harness.namespace("ref")
    port = harness.namespace("port")
    report = {}
    for suffix in _MODULES:
        r = _private_names(sys.modules[ref.pkg_name + suffix])
        p = _private_names(sys.modules[port.pkg_name + suffix])
        report["marshmallow" + suffix] = {"port_only": sorted(p - r), "ref_only": sorted(r - p)}
    rs, ps = set(vars(ref.Schema)), set(vars(port.Schema))
    report["Schema.__dict__"] = {"port_only": sorted(ps - rs), "ref_only": sorted(rs - ps)}
    out = Path(__file__).resolve().parent.parent / "TEST_LOGS" / "api_private_name_differences.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(report, indent=2))
    for key, d in report.items():
        assert not d["ref_only"], f"{key}: private names missing in port: {d['ref_only']}"
