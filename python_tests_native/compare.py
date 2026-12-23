"""Run diff_cases.py under the port (native on / off) and the original marshmallow, compare.

Usage: .venv/bin/python python_tests_native/compare.py   (exit code 1 on any mismatch)
"""
import difflib
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
PORT = os.path.join(ROOT, ".venv", "bin", "python")
REF = os.path.join(ROOT, ".venv-ref", "bin", "python")


def run(python, native=True):
    env = dict(os.environ)
    env["MARSHMALLOW_NATIVE"] = "1" if native else "0"
    env["PYTHONHASHSEED"] = "0"  # set iteration order (unknown keys) is hash dependent
    p = subprocess.run([python, os.path.join(HERE, "diff_cases.py")], capture_output=True, text=True, env=env, cwd=HERE)
    if p.returncode != 0:
        raise SystemExit(f"{python} failed:\n{p.stderr}")
    for line in p.stderr.splitlines():
        if line.startswith("NATIVE_STATS "):
            print(f"{os.path.basename(os.path.dirname(os.path.dirname(python)))}: {line}")
    return json.loads(p.stdout)


def compare(a, b, label):
    bad = 0
    for k in sorted(set(a) | set(b)):
        if a.get(k) != b.get(k):
            bad += 1
            print(f"=== MISMATCH [{label}] {k}")
            sa = (b.get(k) or "").split("), (")
            sb = (a.get(k) or "").split("), (")
            for line in difflib.unified_diff(sa, sb, "reference", "port", lineterm="", n=0):
                print("   ", line[:600])
    return bad


def main():
    ref = run(REF)
    native = run(PORT, True)
    pure = run(PORT, False)
    bad = compare(native, ref, "native vs reference") + compare(pure, ref, "MARSHMALLOW_NATIVE=0 vs reference")
    print(f"cases={len(ref)} mismatches={bad}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
