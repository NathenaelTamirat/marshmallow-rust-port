"""Robustness (not differential): hostile concurrency against the port must never crash the
interpreter. Threads dump/load the *same* schema instances while other threads mutate the
schema, its fields, hooks, class attributes and the inputs. Results under such races are
non-deterministic in the original too, so only "no crash, only marshmallow/Python exceptions,
process exits normally" is asserted. Each run is a separate child process.
"""

from __future__ import annotations

import subprocess
import sys
import textwrap

import pytest

CHILD = textwrap.dedent(
    r"""
    import random, sys, threading, gc
    import marshmallow as ma
    from marshmallow import fields, Schema

    class Inner(Schema):
        x = fields.Int()

    class S(Schema):
        a = fields.Int()
        b = fields.Str()
        n = fields.Nested(Inner)
        l = fields.List(fields.Nested(Inner))

        @ma.post_load
        def pl(self, data, **kw):
            return data

    shared = [S(), S(many=True), S(partial=True)]
    stop = threading.Event()
    errors = []
    rnd = random.Random(SEED)

    def worker(i):
        r = random.Random(SEED + i)
        while not stop.is_set():
            s = r.choice(shared)
            try:
                if s.many:
                    s.load([{"a": "1", "n": {"x": "2"}, "l": [{"x": 3}]}] * r.randint(0, 5))
                    s.dump([{"a": 1, "b": "x", "n": {"x": 2}}] * r.randint(0, 5))
                else:
                    s.load({"a": r.choice(["1", "x"]), "b": "s", "n": {"x": "2"}, "zz": 1})
                    s.dump({"a": 1, "b": "x", "n": {"x": 2}, "l": [{"x": 1}]})
                    s.validate({"a": "x"})
            except ma.ValidationError:
                pass
            except (KeyError, AttributeError, TypeError, ValueError, RuntimeError) as e:
                errors.append(type(e).__name__)

    def mutator():
        r = random.Random(SEED * 7)
        while not stop.is_set():
            s = r.choice(shared)
            op = r.randrange(8)
            try:
                if op == 0:
                    s.load_fields.pop("b", None)
                elif op == 1:
                    f = fields.Str(); f._bind_to_schema("b", s); s.load_fields["b"] = f; s.fields["b"] = f
                elif op == 2:
                    s.dump_fields = dict(s.dump_fields)
                elif op == 3:
                    S._hooks["post_load"] = list(S._hooks["post_load"])
                elif op == 4:
                    s.fields["a"].data_key = r.choice([None, "A"])
                elif op == 5:
                    S.error_messages = {"unknown": r.choice(["u1", "u2"])}
                elif op == 6:
                    s.many = r.random() < 0.5 if s is shared[1] else False
                else:
                    gc.collect()
            except Exception as e:
                errors.append("mutator:" + type(e).__name__)

    ts = [threading.Thread(target=worker, args=(i,)) for i in range(6)] + [threading.Thread(target=mutator) for _ in range(2)]
    for t in ts: t.start()
    threading.Event().wait(DURATION)
    stop.set()
    for t in ts: t.join()
    print("OK", len(errors), sorted(set(errors))[:10])
    """
)


@pytest.mark.parametrize("seed", [1, 2, 3, 4])
def test_concurrent_mutation_never_crashes(seed):
    code = CHILD.replace("SEED", str(seed)).replace("DURATION", "3.0")
    proc = subprocess.run([sys.executable, "-X", "faulthandler", "-c", code], capture_output=True, text=True, timeout=120, check=False)
    assert proc.returncode == 0, f"rc={proc.returncode}\nstdout={proc.stdout[-2000:]}\nstderr={proc.stderr[-4000:]}"
    assert proc.stdout.startswith("OK"), proc.stdout
