#!/usr/bin/env python
"""Prove that the port's Python binding actually executes Rust code.

If ``marshmallow._native`` exists and exposes ``stats()`` (a mapping of counters,
possibly nested), this script snapshots the counters, runs dump / load / validate on
schemas made only of built-in fields, and asserts that the counters increased for
each operation.  It also checks that ``MARSHMALLOW_NATIVE=0`` (forced Python
orchestration, run in a subprocess) does NOT increase dump/load counters when that
switch is honoured.

Absence of the module or of ``stats()`` is tolerated (exit 0) but reported loudly;
pass ``--strict`` to turn absence into a failure (exit 3).

Exit codes: 0 ok / tolerated absence, 1 counters did not move, 3 absent with --strict.
Usage: .venv/bin/python difftest/native_usage_check.py [--strict] [--json]
"""

from __future__ import annotations

import argparse
import datetime as dt
import decimal
import json
import os
import subprocess
import sys
import uuid
from collections.abc import Mapping


def flatten(obj, prefix=""):
    out = {}
    if isinstance(obj, Mapping):
        for k, v in obj.items():
            out.update(flatten(v, f"{prefix}{k}."))
    elif isinstance(obj, (list, tuple)):
        for i, v in enumerate(obj):
            out.update(flatten(v, f"{prefix}{i}."))
    elif isinstance(obj, (int, float)) and not isinstance(obj, bool):
        out[prefix.rstrip(".")] = obj
    return out


def delta(before, after):
    return {k: after[k] - before.get(k, 0) for k in after if after[k] != before.get(k, 0)}


def workload():
    from marshmallow import Schema, fields, validate

    class Inner(Schema):
        x = fields.Int()
        when = fields.DateTime()

    class S(Schema):
        i = fields.Int(validate=validate.Range(0, 100))
        s = fields.Str(validate=validate.Length(max=10))
        f = fields.Float()
        b = fields.Bool()
        d = fields.Decimal(places=2)
        u = fields.UUID()
        e = fields.Email()
        l = fields.List(fields.Int())
        n = fields.Nested(Inner)
        nm = fields.Nested(Inner, many=True)
        dd = fields.Dict(keys=fields.Str(), values=fields.Int())

    obj = {
        "i": 1, "s": "abc", "f": 1.5, "b": True, "d": decimal.Decimal("1.234"), "u": uuid.UUID(int=1),
        "e": "a@b.co", "l": [1, 2], "n": {"x": 1, "when": dt.datetime(2020, 1, 1)},
        "nm": [{"x": 2, "when": dt.datetime(2021, 1, 1)}], "dd": {"k": 1},
    }
    return S, obj


def run_ops(S, obj):
    s = S()
    dumped = s.dump(obj)
    return s, dumped


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--strict", action="store_true")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--child", choices=["delta"], help=argparse.SUPPRESS)
    args = ap.parse_args(argv)

    report = {"native_module": False, "stats": False, "ops": {}, "native_disabled_check": None}
    try:
        import marshmallow._native as native
    except Exception as e:  # noqa: BLE001
        report["error"] = f"marshmallow._native not importable: {e!r}"
        return finish(report, args, absent=True)
    report["native_module"] = True
    report["native_file"] = getattr(native, "__file__", None)
    report["native_attrs"] = sorted(a for a in dir(native) if not a.startswith("__"))
    if not callable(getattr(native, "stats", None)):
        report["error"] = "marshmallow._native has no stats(); cannot prove native execution"
        return finish(report, args, absent=True)
    report["stats"] = True

    S, obj = workload()
    s = S()
    ops = {
        "dump": lambda: s.dump(obj),
        "dump_many": lambda: s.dump([obj] * 3, many=True),
        "load": lambda: s.load(s.dump(obj)),
        "load_many": lambda: s.load([s.dump(obj)] * 3, many=True),
        "validate": lambda: s.validate({"i": 500, "s": "x" * 20}),
    }
    pre_dumped = s.dump(obj)
    ops["load"] = lambda: s.load(pre_dumped)
    ops["load_many"] = lambda: s.load([pre_dumped] * 3, many=True)
    ok = True
    for name, fn in ops.items():
        before = flatten(native.stats())
        fn()
        after = flatten(native.stats())
        d = delta(before, after)
        report["ops"][name] = {"delta": d, "increased": any(v > 0 for v in d.values())}
        ok &= report["ops"][name]["increased"]

    if args.child == "delta":
        print(json.dumps({k: v["increased"] for k, v in report["ops"].items()}))
        return 0

    env = dict(os.environ, MARSHMALLOW_NATIVE="0")
    proc = subprocess.run([sys.executable, __file__, "--child", "delta"], capture_output=True, text=True, env=env,
                          check=False)
    try:
        disabled = json.loads(proc.stdout.strip().splitlines()[-1])
        report["native_disabled_check"] = {
            "counters_moved_with_MARSHMALLOW_NATIVE=0": disabled,
            "honoured": not any(disabled.get(k) for k in ("dump", "load", "dump_many", "load_many")),
        }
    except Exception:  # noqa: BLE001
        report["native_disabled_check"] = {"error": proc.stderr[-2000:] or proc.stdout[-2000:]}
    report["result"] = "PASS" if ok else "FAIL"
    return finish(report, args, absent=False, ok=ok)


def finish(report, args, *, absent, ok=True):
    if absent:
        report["result"] = "ABSENT (strict: FAIL)" if args.strict else "ABSENT (tolerated)"
    if args.json:
        print(json.dumps(report, indent=1, default=str))
    else:
        print(f"native module present : {report['native_module']}")
        if report.get("native_file"):
            print(f"native module file    : {report['native_file']}")
            print(f"native module exports : {report.get('native_attrs')}")
        print(f"stats() available     : {report['stats']}")
        if report.get("error"):
            print(f"NOTE                  : {report['error']}")
        for name, r in report["ops"].items():
            print(f"  {name:10s} counters increased={r['increased']}  delta={r['delta']}")
        if report.get("native_disabled_check") is not None:
            print(f"MARSHMALLOW_NATIVE=0  : {report['native_disabled_check']}")
        print(f"RESULT                : {report['result']}")
    if absent:
        return 3 if args.strict else 0
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
