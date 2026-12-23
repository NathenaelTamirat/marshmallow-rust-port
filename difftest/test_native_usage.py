"""Wraps native_usage_check.py: skipped (with the reason shown) while the port has no
``marshmallow._native.stats()``; a hard failure once stats() exists but counters do not
move during dump/load of built-in schemas."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).with_name("native_usage_check.py")


def test_native_counters_move():
    proc = subprocess.run([sys.executable, str(SCRIPT), "--json"], capture_output=True, text=True, check=False)
    report = json.loads(proc.stdout)
    if not report["stats"]:
        pytest.skip(f"native stats unavailable: {report.get('error')}")
    assert proc.returncode == 0, json.dumps(report, indent=1)
    for name, r in report["ops"].items():
        assert r["increased"], f"{name}: native counters did not increase -> Rust not invoked? {r}"
