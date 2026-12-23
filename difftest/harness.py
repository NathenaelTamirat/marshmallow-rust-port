"""Differential comparison core.

A *scenario* is a function ``scenario(m)`` that receives an implementation
namespace ``m`` (see :func:`namespace`) and exercises the library.  The harness runs
the scenario once with the reference implementation (``marshmallow_ref`` -- the
original marshmallow 4.4.0 sources, renamed) and once with the port
(``marshmallow``), captures the return value or the raised exception, converts both
into a canonical, implementation-independent tree (:func:`canon`) and compares the
trees exactly.

Canonicalisation rules (summary):

* types are identified by module-qualified name; every module name beginning with
  ``marshmallow_ref`` is mapped onto ``marshmallow`` so that e.g.
  ``marshmallow_ref.exceptions.ValidationError`` == ``marshmallow.exceptions.ValidationError``.
  A port class living in a *different* module (e.g. ``marshmallow._native``) is
  therefore reported as a difference.
* dicts keep key order (``list`` of pairs) and record the concrete dict type
  (``dict`` / ``OrderedDict`` / ``defaultdict`` ...).
* ``bool`` vs ``int`` are distinct; ints compare by value; floats compare by their
  IEEE-754 bit pattern (so ``0.0 != -0.0`` and ``nan`` payloads/signs matter).
* ``Decimal`` compares by ``as_tuple()`` (sign, digits, exponent) so ``1.0 != 1.00``.
* ``datetime``/``time`` compare all components incl. ``fold`` and the tzinfo's
  class, ``utcoffset`` and ``tzname``.
* ``ValidationError`` compares ``messages``, ``valid_data``, ``field_name``,
  ``data``, ``kwargs``, ``args`` and the type of ``__cause__``; other exceptions
  compare type and ``args`` (optionally only the type).
* the ``missing`` sentinel is compared as a sentinel (port ``missing`` == ref
  ``missing``; a port returning the *ref* sentinel or vice versa is a difference
  only by identity of module, which is impossible in practice).
* sets/frozensets are compared order-insensitively, ``OrderedSet`` in order.
* arbitrary user objects compare by class qualname and canonicalised ``__dict__``.
"""

from __future__ import annotations

import collections
import dataclasses
import datetime as dt
import decimal
import enum
import importlib
import ipaddress
import os
import pickle
import re
import struct
import subprocess
import sys
import textwrap
import threading
import traceback
import types
import uuid
from collections.abc import Callable
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
REF_ROOT = HERE / "_ref"

PORT_NAME = "marshmallow"
REF_NAME = "marshmallow_ref"

_SUBMODULES = (
    "fields",
    "validate",
    "utils",
    "class_registry",
    "error_store",
    "exceptions",
    "orderedset",
    "decorators",
    "constants",
    "types",
    "schema",
    "experimental",
    "experimental.context",
)


# --------------------------------------------------------------------------------------
# Implementation namespaces
# --------------------------------------------------------------------------------------


class Impl(types.SimpleNamespace):
    """Namespace handed to scenarios.

    Attributes mirror the public API (``m.Schema``, ``m.fields``, ``m.validate``,
    ``m.ValidationError``, ``m.EXCLUDE``, ``m.missing``, ``m.pre_load`` ...), plus the
    submodules (``m.utils``, ``m.class_registry``, ``m.error_store``, ``m.exceptions``,
    ``m.orderedset``, ``m.decorators``, ``m.constants``, ``m.schema``), ``m.Context``
    (experimental), ``m.pkg`` (the top-level module), ``m.name`` ("ref"/"port") and
    ``m.log`` -- a fresh list per run for recording side effects (hook call order...).
    """

    def capture(self, fn: Callable, *args, **kwargs) -> Outcome:
        """Call ``fn`` and capture its result *or* exception as an :class:`Outcome`."""
        return capture(fn, *args, **kwargs)

    def rec(self, *items):
        """Append a record to the side-effect log and return the first item.

        Records made while the harness itself inspects user objects (see
        ``_HARNESS_QUIET``) are dropped: they are not calls marshmallow made.
        """
        if not getattr(_HARNESS_QUIET, "on", False):
            self.log.append(items if len(items) != 1 else items[0])
        return items[0] if items else None


# Set while harness bookkeeping (not marshmallow) touches user objects, e.g. reading the
# keys of a Mapping passed to the reference ``Schema._deserialize``. Thread-local so
# concurrent scenarios are unaffected.
_HARNESS_QUIET = threading.local()


def _import_impl(pkg_name: str):
    pkg = importlib.import_module(pkg_name)
    for sub in _SUBMODULES:
        importlib.import_module(f"{pkg_name}.{sub}")
    return pkg


def ensure_ref_on_path():
    if str(REF_ROOT) not in sys.path:
        sys.path.insert(0, str(REF_ROOT))


def namespace(which: str) -> Impl:
    """Build a fresh namespace for ``"ref"`` or ``"port"``."""
    ensure_ref_on_path()
    pkg_name = REF_NAME if which == "ref" else PORT_NAME
    pkg = _import_impl(pkg_name)
    sub = {s.replace(".", "_"): sys.modules[f"{pkg_name}.{s}"] for s in _SUBMODULES}
    ns = Impl(
        name=which,
        pkg=pkg,
        pkg_name=pkg_name,
        log=[],
        Schema=pkg.Schema,
        SchemaOpts=pkg.SchemaOpts,
        ValidationError=pkg.ValidationError,
        EXCLUDE=pkg.EXCLUDE,
        INCLUDE=pkg.INCLUDE,
        RAISE=pkg.RAISE,
        missing=pkg.missing,
        pre_load=pkg.pre_load,
        post_load=pkg.post_load,
        pre_dump=pkg.pre_dump,
        post_dump=pkg.post_dump,
        validates=pkg.validates,
        validates_schema=pkg.validates_schema,
        Context=sub["experimental_context"].Context,
        **{k: v for k, v in sub.items() if k not in ("experimental_context",)},
    )
    return ns


def port_module():
    return _import_impl(PORT_NAME)


def ref_module():
    ensure_ref_on_path()
    return _import_impl(REF_NAME)


# --------------------------------------------------------------------------------------
# Outcomes
# --------------------------------------------------------------------------------------


@dataclasses.dataclass
class Outcome:
    ok: bool
    value: Any = None
    exc: BaseException | None = None
    tb: str | None = None

    def __repr__(self):
        if self.ok:
            return f"Outcome(ok, {self.value!r})"
        return f"Outcome(raise {type(self.exc).__name__}: {self.exc!r})"


def capture(fn: Callable, *args, **kwargs) -> Outcome:
    try:
        return Outcome(True, fn(*args, **kwargs))
    except RecursionError as exc:  # keep traceback short
        return Outcome(False, exc=exc, tb="RecursionError")
    except Exception as exc:  # noqa: BLE001
        return Outcome(False, exc=exc, tb=traceback.format_exc(limit=30))


# --------------------------------------------------------------------------------------
# Canonicalisation
# --------------------------------------------------------------------------------------


def canon_module(modname: str | None) -> str:
    if not modname:
        return str(modname)
    if modname == REF_NAME or modname.startswith(REF_NAME + "."):
        return PORT_NAME + modname[len(REF_NAME) :]
    return modname


def type_name(tp: type) -> str:
    return f"{canon_module(getattr(tp, '__module__', None))}.{getattr(tp, '__qualname__', tp.__name__)}"


_ADDR = re.compile(r"0x[0-9a-fA-F]{6,16}")


def scrub(s: str) -> str:
    """Replace memory addresses (``0x10b2496c0``) which differ between runs."""
    return _ADDR.sub("0x?", s) if "0x" in s else s


def float_bits(x: float) -> str:
    return struct.pack("<d", x).hex()


class CanonOptions:
    def __init__(self, *, exc_args: bool = True, exc_cause: bool = True, max_depth: int = 10_000):
        self.exc_args = exc_args
        self.exc_cause = exc_cause
        self.max_depth = max_depth


def _is_missing(obj) -> bool:
    tp = type(obj)
    return tp.__name__ == "_Missing" and canon_module(tp.__module__) == "marshmallow.constants"


def canon(obj: Any, opts: CanonOptions | None = None) -> Any:
    """Convert ``obj`` into a hashable-ish canonical tree of tuples/lists/str/int."""
    opts = opts or CanonOptions()
    return _Canon(opts).run(obj)


class _Canon:
    def __init__(self, opts: CanonOptions):
        self.opts = opts
        self.active: set[int] = set()

    def run(self, obj):
        # Iterative deep structures (depth 200+) would hit Python's recursion limit
        # in a naive recursive canonicaliser; raise the limit temporarily.
        old = sys.getrecursionlimit()
        try:
            sys.setrecursionlimit(max(old, 200_000))
            return self.c(obj, 0)
        finally:
            sys.setrecursionlimit(old)

    def c(self, obj, depth):  # noqa: PLR0911
        if depth > self.opts.max_depth:
            return ("<max-depth>",)
        if obj is None:
            return ("None",)
        if obj is True or obj is False:
            return ("bool", obj)
        tp = type(obj)
        if _is_missing(obj):
            return ("missing",)
        if tp is int:
            return ("int", obj)
        if tp is float:
            return ("float", float_bits(obj), repr(obj))
        if tp is str:
            return ("str", scrub(obj))
        if tp is bytes:
            return ("bytes", obj)
        if tp is complex:
            return ("complex", float_bits(obj.real), float_bits(obj.imag))
        if isinstance(obj, decimal.Decimal):
            t = obj.as_tuple()
            return ("Decimal", type_name(tp), t.sign, t.digits, t.exponent)
        if isinstance(obj, enum.Enum):
            return ("enum", type_name(tp), obj.name, self.c(obj.value, depth + 1))
        if isinstance(obj, bool):  # bool subclass? (not possible) keep for safety
            return ("bool", bool(obj))
        if isinstance(obj, int):
            return ("intsub", type_name(tp), int(obj))
        if isinstance(obj, float):
            return ("floatsub", type_name(tp), float_bits(float(obj)))
        if isinstance(obj, str):
            return ("strsub", type_name(tp), scrub(str(obj)))
        if isinstance(obj, dt.datetime):
            return (
                "datetime",
                type_name(tp),
                (obj.year, obj.month, obj.day, obj.hour, obj.minute, obj.second, obj.microsecond, obj.fold),
                self.tz(obj.tzinfo, obj),
            )
        if isinstance(obj, dt.date):
            return ("date", type_name(tp), (obj.year, obj.month, obj.day))
        if isinstance(obj, dt.time):
            return (
                "time",
                type_name(tp),
                (obj.hour, obj.minute, obj.second, obj.microsecond, obj.fold),
                self.tz(obj.tzinfo, None),
            )
        if isinstance(obj, dt.timedelta):
            return ("timedelta", type_name(tp), (obj.days, obj.seconds, obj.microseconds))
        if isinstance(obj, dt.tzinfo):
            return self.tz(obj, None)
        if isinstance(obj, uuid.UUID):
            return ("uuid", type_name(tp), obj.int)
        if isinstance(
            obj,
            (
                ipaddress.IPv4Address,
                ipaddress.IPv6Address,
                ipaddress.IPv4Interface,
                ipaddress.IPv6Interface,
                ipaddress.IPv4Network,
                ipaddress.IPv6Network,
            ),
        ):
            return ("ip", type_name(tp), str(obj), getattr(obj, "scope_id", None))
        if isinstance(obj, BaseException):
            return self.exc(obj, depth)
        if isinstance(obj, Outcome):
            if obj.ok:
                return ("ok", self.c(obj.value, depth + 1))
            return ("raise", self.c(obj.exc, depth + 1))
        oid = id(obj)
        if oid in self.active:
            return ("<cycle>", type_name(tp))
        self.active.add(oid)
        try:
            return self.container(obj, tp, depth)
        finally:
            self.active.discard(oid)

    def container(self, obj, tp, depth):  # noqa: PLR0911
        c = self.c
        if isinstance(obj, dict):
            extra = ()
            if isinstance(obj, collections.defaultdict):
                extra = (getattr(obj.default_factory, "__qualname__", repr(obj.default_factory)),)
            return (
                "dict",
                type_name(tp),
                extra,
                [(c(k, depth + 1), c(v, depth + 1)) for k, v in list(obj.items())],
            )
        if isinstance(obj, (list, tuple)):
            return (
                "seq",
                type_name(tp),
                [c(v, depth + 1) for v in obj],
                tuple(obj._fields) if hasattr(obj, "_fields") else (),
            )
        if isinstance(obj, (set, frozenset)):
            items = [c(v, depth + 1) for v in obj]
            return ("set", type_name(tp), sorted(items, key=repr))
        if isinstance(obj, types.MappingProxyType):
            return ("mappingproxy", [(c(k, depth + 1), c(v, depth + 1)) for k, v in obj.items()])
        mod = canon_module(getattr(tp, "__module__", ""))
        if tp.__name__ == "OrderedSet" and mod.startswith("marshmallow"):
            return ("OrderedSet", type_name(tp), [c(v, depth + 1) for v in obj])
        if isinstance(obj, (types.FunctionType, types.BuiltinFunctionType, types.MethodType)):
            return ("callable", type(obj).__name__, getattr(obj, "__qualname__", repr(obj)))
        if isinstance(obj, type):
            return ("type", type_name(obj))
        if isinstance(obj, types.ModuleType):
            return ("module", canon_module(obj.__name__))
        if isinstance(obj, types.GeneratorType):
            return ("generator",)
        if isinstance(obj, bytearray):
            return ("bytearray", bytes(obj))
        if isinstance(obj, memoryview):
            return ("memoryview", obj.tobytes())
        if isinstance(obj, range):
            return ("range", obj.start, obj.stop, obj.step)
        # marshmallow objects: Schema / Field / Validator instances -> class + repr-ish
        if mod.startswith("marshmallow") or any(
            canon_module(b.__module__).startswith("marshmallow.") for b in tp.__mro__[1:]
        ):
            base = next(
                (b for b in tp.__mro__ if canon_module(b.__module__).startswith("marshmallow.")),
                tp,
            )
            return ("mmobj", type_name(tp), type_name(base))
        d = getattr(obj, "__dict__", None)
        if isinstance(d, dict):
            return ("object", type_name(tp), [(k, c(v, depth + 1)) for k, v in d.items()])
        slots = getattr(tp, "__slots__", None)
        if slots:
            return ("object", type_name(tp), [(s, c(getattr(obj, s, None), depth + 1)) for s in slots])
        try:
            r = repr(obj)
        except Exception as e:  # noqa: BLE001
            r = f"<repr failed: {type(e).__name__}>"
        return ("opaque", type_name(tp), scrub(r))

    def tz(self, tzinfo, when):
        if tzinfo is None:
            return ("tz", None)
        try:
            off = tzinfo.utcoffset(when)
        except Exception as e:  # noqa: BLE001
            off = f"<err {type(e).__name__}>"
        try:
            name = tzinfo.tzname(when)
        except Exception as e:  # noqa: BLE001
            name = f"<err {type(e).__name__}>"
        key = getattr(tzinfo, "key", None)
        return ("tz", type_name(type(tzinfo)), str(off), name, key)

    def exc(self, e: BaseException, depth):
        tp = type(e)
        out: dict[str, Any] = {"type": type_name(tp)}
        if isinstance(e, RecursionError):
            return ("exc", tuple(out.items()))
        is_ve = tp.__name__ == "ValidationError" and canon_module(tp.__module__) == "marshmallow.exceptions"
        if is_ve or (hasattr(e, "messages") and hasattr(e, "valid_data")):
            out["messages"] = self.c(getattr(e, "messages", None), depth + 1)
            out["valid_data"] = self.c(getattr(e, "valid_data", None), depth + 1)
            out["field_name"] = self.c(getattr(e, "field_name", None), depth + 1)
            out["data"] = self.c(getattr(e, "data", None), depth + 1)
            out["kwargs"] = self.c(getattr(e, "kwargs", None), depth + 1)
            out["args"] = self.c(e.args, depth + 1)
        elif self.opts.exc_args:
            out["args"] = self.c(e.args, depth + 1)
        if self.opts.exc_cause:
            cause = e.__cause__
            out["cause"] = type_name(type(cause)) if cause is not None else None
            # implicit chaining is user-visible too (printed tracebacks: "During handling of
            # the above exception, another exception occurred")
            ctx = e.__context__
            out["context"] = type_name(type(ctx)) if ctx is not None else None
            out["suppress_context"] = e.__suppress_context__
        return ("exc", tuple(out.items()))


# --------------------------------------------------------------------------------------
# Diffing
# --------------------------------------------------------------------------------------


# ---- unknown-key order relaxation ---------------------------------------------------
#
# marshmallow iterates ``set(data) - fields`` (schema.py:695) to handle unknown keys, so
# the ORDER of unknown keys in RAISE error dicts / INCLUDE results is hash-seed dependent
# (an implementation detail; differs between processes).  We therefore accept a dict
# whose keys are reordered iff
#   * both sides have the same keys with equal values,
#   * the keys that are NOT "unknown" appear in exactly the same order, and
#   * the "unknown" keys occupy exactly the same positions.
# A key is "unknown" iff it is a str that (a) was a key of some Mapping passed to
# ``Schema._deserialize`` during the REFERENCE run and (b) is not the name, data_key or
# attribute (or first component of a dotted attribute) of ANY field bound to ANY schema
# in that run (both recorded passively by wrapping ``marshmallow_ref.Schema``).
# Everything else -- field order, error order, hook order -- is compared exactly.


# DIFFTEST_STRICT_ORDER=1 turns the relaxation off: unknown keys must then appear in exactly
# the reference's order too (both packages run in one process, so they share the hash seed).
_STRICT_ORDER = os.environ.get("DIFFTEST_STRICT_ORDER") == "1"


def _is_unknown_key(k, known) -> bool:
    # ``known`` is the set of ELIGIBLE unknown keys (input keys minus field keys)
    return not _STRICT_ORDER and known is not None and isinstance(k, tuple) and len(k) == 2 and k[0] == "str" and k[1] in known


def _dict_order_ok(ka, kb, known) -> bool:
    if known is None or sorted(map(repr, ka)) != sorted(map(repr, kb)):
        return False
    ua = [i for i, k in enumerate(ka) if _is_unknown_key(k, known)]
    ub = [i for i, k in enumerate(kb) if _is_unknown_key(k, known)]
    if ua != ub or len(ua) < 2:
        return False
    return [k for k in ka if not _is_unknown_key(k, known)] == [k for k in kb if not _is_unknown_key(k, known)]


def _iter_equal(a, b) -> bool:
    """Exact ``a == b`` for canonical trees without C recursion (CPython 3.12 caps nested
    tuple/list comparison depth regardless of ``sys.setrecursionlimit``)."""
    stack = [(a, b)]
    while stack:
        x, y = stack.pop()
        if type(x) is not type(y):
            return False
        if isinstance(x, (tuple, list)):
            if len(x) != len(y):
                return False
            stack.extend(zip(x, y))
        elif x != y:
            return False
    return True


def _safe_eq(a, b) -> bool:
    try:
        return a == b
    except RecursionError:
        return _iter_equal(a, b)


def tree_equal(a, b, known=None) -> bool:
    """Exact equality of canonical trees, except the unknown-key order relaxation."""
    if _safe_eq(a, b):
        return True
    if known is None:
        return False
    old = sys.getrecursionlimit()
    sys.setrecursionlimit(max(old, 200_000))
    try:
        return _teq(a, b, known)
    finally:
        sys.setrecursionlimit(old)


def _teq(a, b, known) -> bool:
    if _safe_eq(a, b):
        return True
    if type(a) is not type(b):
        return False
    if isinstance(a, tuple):
        if len(a) != len(b) or (a and a[0] != b[0]):
            return False
        if a and a[0] == "dict" and len(a) == 4:
            if a[1] != b[1] or a[2] != b[2]:
                return False
            ka = [k for k, _ in a[3]]
            kb = [k for k, _ in b[3]]
            if ka != kb and not _dict_order_ok(ka, kb, known):
                return False
            db = {repr(k): v for k, v in b[3]}
            return all(_teq(v, db.get(repr(k), ("<absent>",)), known) for k, v in a[3])
        return all(_teq(x, y, known) for x, y in zip(a, b, strict=True))
    if isinstance(a, list):
        return len(a) == len(b) and all(_teq(x, y, known) for x, y in zip(a, b, strict=True))
    return False


def diff(a, b, path="$", out=None, limit=25, known=None):
    """Return a list of human readable difference strings between canonical trees."""
    if out is None:
        out = []
    if len(out) >= limit:
        return out
    if _safe_eq(a, b) or (known is not None and tree_equal(a, b, known)):
        return out
    if type(a) is not type(b):
        out.append(f"{path}: {short(a)}  !=  {short(b)}")
        return out
    if isinstance(a, tuple):
        if len(a) and len(b) and a[0] != b[0]:
            out.append(f"{path}: kind {a[0]!r} != {b[0]!r}:  {short(a)}  !=  {short(b)}")
            return out
        if a and a[0] == "dict" and len(a) == 4 and len(b) == 4:
            if a[1] != b[1]:
                out.append(f"{path}: dict type {a[1]} != {b[1]}")
            ka = [k for k, _ in a[3]]
            kb = [k for k, _ in b[3]]
            if ka != kb and not _dict_order_ok(ka, kb, known):
                if sorted(map(repr, ka)) == sorted(map(repr, kb)):
                    out.append(f"{path}: key ORDER differs: ref={[_k(k) for k in ka]} port={[_k(k) for k in kb]}")
                else:
                    out.append(
                        f"{path}: keys differ: only-ref={[_k(k) for k in ka if k not in kb]} "
                        f"only-port={[_k(k) for k in kb if k not in ka]}"
                    )
            db = dict((repr(k), v) for k, v in b[3])
            for k, v in a[3]:
                if repr(k) in db:
                    diff(v, db[repr(k)], f"{path}[{_k(k)}]", out, limit, known)
            return out
        if a and a[0] == "exc":
            da, db_ = dict(a[1]), dict(b[1])
            for k in list(da) + [k for k in db_ if k not in da]:
                if da.get(k, "<absent>") != db_.get(k, "<absent>"):
                    diff(da.get(k, "<absent>"), db_.get(k, "<absent>"), f"{path}.{k}", out, limit, known)
            return out
        if len(a) != len(b):
            out.append(f"{path}: {short(a)}  !=  {short(b)}")
            return out
        for i, (x, y) in enumerate(zip(a, b, strict=True)):
            if x != y:
                diff(x, y, f"{path}<{i}>", out, limit, known)
        return out
    if isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path}: length {len(a)} != {len(b)}")
        for i, (x, y) in enumerate(zip(a, b, strict=False)):
            if x != y:
                diff(x, y, f"{path}[{i}]", out, limit, known)
        return out
    out.append(f"{path}: {short(a)}  !=  {short(b)}")
    return out


def _k(k):
    if isinstance(k, tuple) and len(k) == 2 and k[0] in ("str", "int"):
        return k[1]
    return short(k, 60)


def short(x, n=300):
    try:
        r = repr(x)
    except RecursionError:  # a very deep canonical tree: show its outer layers only
        r = _shallow_repr(x, 6)
    return r if len(r) <= n else r[: n - 3] + "..."


def _shallow_repr(x, depth):
    if depth <= 0:
        return "..."
    if isinstance(x, tuple):
        return "(" + ", ".join(_shallow_repr(i, depth - 1) for i in x[:6]) + (", ...)" if len(x) > 6 else ")")
    if isinstance(x, list):
        return "[" + ", ".join(_shallow_repr(i, depth - 1) for i in x[:6]) + (", ...]" if len(x) > 6 else "]")
    try:
        return repr(x)
    except RecursionError:
        return "<deep>"


# --------------------------------------------------------------------------------------
# Running scenarios
# --------------------------------------------------------------------------------------


class Mismatch(AssertionError):
    pass


@dataclasses.dataclass
class Comparison:
    ref: Outcome
    port: Outcome
    ref_canon: Any
    port_canon: Any
    ref_log: Any
    port_log: Any
    known: frozenset | None = None

    @property
    def equal(self) -> bool:
        return tree_equal(self.ref_canon, self.port_canon, self.known) and tree_equal(
            self.ref_log, self.port_log, self.known
        )

    def report(self, title="") -> str:
        lines = [f"DIFFERENTIAL MISMATCH {title}".rstrip()]
        for d in diff(self.ref_canon, self.port_canon, known=self.known):
            lines.append("  result " + d)
        if not tree_equal(self.ref_log, self.port_log, self.known):
            for d in diff(self.ref_log, self.port_log, "$log", known=self.known):
                lines.append("  log    " + d)
        lines.append(f"  ref : {short(self.ref, 600)}")
        lines.append(f"  port: {short(self.port, 600)}")
        if not self.port.ok and self.port.tb and (self.ref.ok or self.ref.tb != self.port.tb):
            lines.append("  port traceback (tail):")
            lines.append(textwrap.indent("\n".join(self.port.tb.splitlines()[-12:]), "    "))
        if not self.ref.ok and self.ref.tb:
            lines.append("  ref traceback (tail):")
            lines.append(textwrap.indent("\n".join(self.ref.tb.splitlines()[-6:]), "    "))
        return "\n".join(lines)


class _KnownKeyRecorder:
    """Passively record, in the REFERENCE package only, (a) the names/data_keys/
    attributes of every field bound to a schema and (b) every str key of every Mapping
    passed to ``Schema._deserialize``.  ``eligible = input keys - field keys`` is the
    set of keys that can be "unknown" keys (used only for the unknown-key order
    relaxation).  The wrappers never alter arguments, results or exceptions."""

    _lock = threading.Lock()

    def __init__(self, schema_cls):
        self.schema_cls = schema_cls
        self.field_keys: set[str] = set()
        self.input_keys: set[str] = set()

    @property
    def eligible(self) -> frozenset:
        return frozenset(self.input_keys - self.field_keys)

    def __enter__(self):
        from collections.abc import Mapping

        self._lock.acquire()
        cls = self.schema_cls
        self.orig_bind = orig_bind = cls.__dict__["_bind_field"]
        self.orig_deser = orig_deser = cls.__dict__["_deserialize"]
        field_keys, input_keys = self.field_keys, self.input_keys

        def _bind_field(schema_self, field_name, field_obj):
            try:
                return orig_bind(schema_self, field_name, field_obj)
            finally:
                for k in (field_name, getattr(field_obj, "data_key", None), getattr(field_obj, "attribute", None)):
                    if isinstance(k, str):
                        field_keys.add(k)
                        field_keys.add(k.split(".", 1)[0])

        def _deserialize(schema_self, data, *args, **kwargs):
            # This runs on the REFERENCE side only, so it must not add observable calls.
            # dict and dict subclasses: dict.keys() reads the C storage without
            # dispatching to overridden __iter__/keys/__len__. Other Mappings have to be
            # iterated; their protocol calls are kept out of the side-effect log.
            if isinstance(data, Mapping):
                prev = getattr(_HARNESS_QUIET, "on", False)
                _HARNESS_QUIET.on = True
                try:
                    keys = list(dict.keys(data)) if isinstance(data, dict) else list(data)
                    input_keys.update(k for k in keys if isinstance(k, str))
                except Exception:  # noqa: BLE001  (hostile mappings: record nothing)
                    pass
                finally:
                    _HARNESS_QUIET.on = prev
            return orig_deser(schema_self, data, *args, **kwargs)

        _deserialize.__wrapped__ = orig_deser
        cls._bind_field = _bind_field
        cls._deserialize = _deserialize
        return self

    def __exit__(self, *exc):
        self.schema_cls._bind_field = self.orig_bind
        self.schema_cls._deserialize = self.orig_deser
        self._lock.release()


def run_one(scenario: Callable, which: str, *args, **kwargs) -> tuple[Outcome, list]:
    out, log, _ = run_one_known(scenario, which, *args, **kwargs)
    return out, log


def run_one_known(scenario: Callable, which: str, *args, **kwargs):
    m = namespace(which)
    if which != "ref":
        return capture(scenario, m, *args, **kwargs), m.log, None
    with _KnownKeyRecorder(m.Schema) as rec:
        out = capture(scenario, m, *args, **kwargs)
    return out, m.log, rec.eligible


def compare(
    scenario: Callable,
    *args,
    exc_args: bool = True,
    exc_cause: bool = True,
    canon_fn: Callable | None = None,
    **kwargs,
) -> Comparison:
    """Run ``scenario`` with both implementations and return a :class:`Comparison`.

    ``canon_fn`` may post-process an outcome *value* (applied identically to both
    sides) before canonicalisation -- used e.g. to compare only exception types.
    """
    opts = CanonOptions(exc_args=exc_args, exc_cause=exc_cause)
    ref, ref_log, known = run_one_known(scenario, "ref", *args, **kwargs)
    port, port_log = run_one(scenario, "port", *args, **kwargs)
    if canon_fn is not None:
        ref_c = canon(canon_fn(ref), opts)
        port_c = canon(canon_fn(port), opts)
    else:
        ref_c = canon(ref, opts)
        port_c = canon(port, opts)
    return Comparison(ref, port, ref_c, port_c, canon(ref_log, opts), canon(port_log, opts), known)


class ScenarioBug(AssertionError):
    pass


def assert_same(
    scenario: Callable, *args, title: str | None = None, may_raise: bool = False, **kwargs
) -> Comparison:
    """Compare and raise :class:`Mismatch` on any difference.

    Unless ``may_raise=True``, the *reference* run must complete without raising at
    top level: otherwise a broken scenario (NameError, typo...) failing identically
    in both implementations would pass vacuously.  Scenarios capture expected
    exceptions per operation with ``m.capture``.
    """
    cmp = compare(scenario, *args, **kwargs)
    if not cmp.equal:
        raise Mismatch(cmp.report(title or getattr(scenario, "__name__", "")))
    if not may_raise and not cmp.ref.ok:
        raise ScenarioBug(
            f"scenario {getattr(scenario, '__name__', scenario)!r} raised in the REFERENCE run "
            f"(scenario bug?):\n{cmp.ref.tb}"
        )
    return cmp


# --------------------------------------------------------------------------------------
# Scenario collection helpers
# --------------------------------------------------------------------------------------


def scenario(fn=None, **options):
    """Decorator attaching comparison options to a scenario function."""

    def deco(f):
        f.__difftest_options__ = options
        return f

    return deco(fn) if fn is not None else deco


def collect(module_globals: dict, prefix: str = "sc_"):
    """Create a parametrised pytest test from every ``sc_*`` function in a module."""
    import pytest

    items = [
        (k, v)
        for k, v in module_globals.items()
        if k.startswith(prefix) and callable(v)
    ]

    @pytest.mark.parametrize("fn", [v for _, v in items], ids=[k[len(prefix) :] for k, _ in items])
    def test_scenario(fn):
        opts = getattr(fn, "__difftest_options__", {})
        assert_same(fn, **opts)

    return test_scenario


# --------------------------------------------------------------------------------------
# Subprocess isolation (for scenarios that may crash the interpreter, e.g. unbounded
# native recursion).  Each implementation runs in its own child process so that a crash
# of the port is reported (and does not kill the test session).
# --------------------------------------------------------------------------------------

_CHILD = r"""
import pickle, sys, importlib, faulthandler, threading
faulthandler.enable()
sys.path.insert(0, {here!r})
import harness
mod = importlib.import_module({module!r})
fn = getattr(mod, {func!r})
box = {{}}

def main():
    if {unbounded!r}:
        # Ground-truth mode: the *reference* re-run with Python's frame limit lifted, to
        # learn what a nesting that only failed because of CPython's frame budget returns.
        sys.setrecursionlimit(1_000_000)
    out, log, known = harness.run_one_known(fn, {which!r})
    opts = harness.CanonOptions(exc_args={exc_args!r}, exc_cause={exc_cause!r})
    res = (harness.canon(out, opts), harness.canon(log, opts), harness.short(out, 2000), out.tb, known)
    # Pickling a canonical tree of a deep result recurses once per level: lift the limit
    # (on a big thread stack) so the harness itself never fails on a legitimately deep result.
    # (The C pickler has a fixed C-recursion cap in 3.12, so use the pure-Python one.)
    sys.setrecursionlimit(1_000_000)
    import io
    buf = io.BytesIO()
    pickle._Pickler(buf, protocol=pickle.HIGHEST_PROTOCOL).dump(res)
    box["payload"] = buf.getvalue()

threading.stack_size(1 << 30)
t = threading.Thread(target=main)
t.start()
t.join()
if "payload" not in box:
    sys.exit(3)
sys.stdout.buffer.write(b"\n@@PICKLE@@" + box["payload"])
"""


def _run_child(module, func, which, exc_args, exc_cause, timeout, unbounded=False):
    code = _CHILD.format(
        here=str(HERE), module=module, func=func, which=which, exc_args=exc_args, exc_cause=exc_cause,
        unbounded=unbounded,
    )
    env = dict(os.environ)
    env["PYTHONPATH"] = os.pathsep.join([str(HERE), str(REF_ROOT), env.get("PYTHONPATH", "")])
    proc = subprocess.run(
        [sys.executable, "-c", code], capture_output=True, timeout=timeout, cwd=str(HERE), env=env, check=False
    )
    if proc.returncode != 0 or b"@@PICKLE@@" not in proc.stdout:
        return (
            ("crash", proc.returncode),
            [],
            f"<child crashed rc={proc.returncode}>",
            proc.stderr.decode(errors="replace")[-3000:],
            None,
        )
    return pickle.loads(proc.stdout.split(b"@@PICKLE@@", 1)[1])


NO_ORACLE = object()


class _OracleNS:
    """Passed to ``<func>_oracle``; oracles must build expected values without marshmallow."""

    name = "oracle"


_RECURSION = ("raise", ("exc", (("type", "builtins.RecursionError"),)))

#: Every accepted "port went deeper than CPython's frame budget" case, for the reports.
DEEPER_THAN_REFERENCE: list[str] = []


def _is_recursion_error(node) -> bool:
    return isinstance(node, tuple) and len(node) >= 2 and node[0] == "raise" and node[1] == _RECURSION[1]


def _top_items(tree):
    """Elements of a scenario's top-level returned list, or None if it isn't one."""
    if isinstance(tree, tuple) and len(tree) == 2 and tree[0] == "ok":
        inner = tree[1]
        if isinstance(inner, tuple) and len(inner) >= 3 and inner[0] == "seq":
            return inner[2]
    return None


def compare_isolated(
    module: str, func: str, *, exc_args=True, exc_cause=True, timeout=600, deeper_than_reference_ok=False
):
    """Run ref and port each in its own child process and compare exactly.

    ``deeper_than_reference_ok`` (documented in KNOWN_GAPS.md, "recursion budget"): the
    native engine does not spend ~5 CPython frames per nesting level, so a structure whose
    *only* reference outcome is ``RecursionError`` may legitimately succeed in the port.
    That is accepted for a top-level scenario item **only** if the port's value is exactly
    equal to the reference re-run with the frame limit lifted (ground truth). A port
    ``RecursionError`` where the reference succeeded, any other exception, any crash, or a
    wrong deep value is still a mismatch.
    """
    results = {which: _run_child(module, func, which, exc_args, exc_cause, timeout) for which in ("ref", "port")}
    r, p = results["ref"], results["port"]
    known = r[4]
    r_out = r[0]
    accepted = []
    if deeper_than_reference_ok and not tree_equal(r_out, p[0], known):
        ri, pi = _top_items(r_out), _top_items(p[0])
        if ri is not None and pi is not None and len(ri) == len(pi):
            truth = _run_child(module, func, "ref", exc_args, exc_cause, timeout, unbounded=True)
            ti = _top_items(truth[0])
            # CPython 3.12 also has a fixed C-recursion cap that setrecursionlimit cannot lift,
            # so past a few thousand levels even the unbounded reference raises. There the
            # scenario must supply an independent iterative oracle ``<func>_oracle(m)`` that
            # returns the expected plain value per item (NO_ORACLE = none).
            oracle_fn = getattr(importlib.import_module(module), func + "_oracle", None)
            oracle = oracle_fn(_OracleNS) if oracle_fn else None
            opts = CanonOptions(exc_args=exc_args, exc_cause=exc_cause)
            if ti is not None and len(ti) == len(ri):
                merged = list(ri)
                for i, (a, b, t) in enumerate(zip(ri, pi, ti)):
                    if not _is_recursion_error(a) or _is_recursion_error(b):
                        continue
                    if not _is_recursion_error(t):
                        ok, how = tree_equal(b, t, known), "reference with frame limit lifted"
                    elif oracle is not None and oracle[i] is not NO_ORACLE:
                        ok, how = tree_equal(b, canon(Outcome(True, oracle[i]), opts), known), "iterative oracle"
                    else:
                        ok = False
                    if ok:
                        merged[i] = b
                        accepted.append(f"{module}.{func}[{i}] (checked against {how})")
                r_out = (r_out[0], (r_out[1][0], r_out[1][1], merged, *r_out[1][3:]))
    if not (tree_equal(r_out, p[0], known) and tree_equal(r[1], p[1], known)):
        lines = [f"DIFFERENTIAL MISMATCH (isolated) {module}.{func}"]
        lines += ["  result " + d for d in diff(r_out, p[0], known=known)]
        lines += ["  log    " + d for d in diff(r[1], p[1], "$log", known=known)]
        lines.append(f"  ref : {short(r[2], 600)}")
        lines.append(f"  port: {short(p[2], 600)}")
        if p[3]:
            lines.append("  port stderr/tb tail:\n" + textwrap.indent(str(p[3])[-2000:], "    "))
        raise Mismatch("\n".join(lines))
    DEEPER_THAN_REFERENCE.extend(accepted)
    return r, accepted


def run_threads(fn: Callable, n_threads: int, *args) -> list:
    """Run ``fn(*args)`` concurrently in ``n_threads`` threads; return outcomes in order."""
    results: list = [None] * n_threads
    barrier = threading.Barrier(n_threads)

    def worker(i):
        barrier.wait()
        results[i] = capture(fn, *args)

    ts = [threading.Thread(target=worker, args=(i,)) for i in range(n_threads)]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    return results
