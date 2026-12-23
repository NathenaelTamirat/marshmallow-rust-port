"""pytest plugin: print marshmallow._native counters at the end of a run.

Usage: PYTHONPATH=python_tests_native .venv/bin/python -m pytest -p native_stats_plugin tests
"""

import sys


def pytest_sessionfinish(session, exitstatus):
    from marshmallow import schema

    print(f"\nPython {sys.version.split()[0]} ({sys.implementation.name})")
    print("marshmallow native enabled:", schema._NATIVE)
    if not schema._NATIVE:
        print("native unavailable reason:", schema._NATIVE_UNAVAILABLE_REASON)
    try:
        from marshmallow import _native
    except Exception as exc:  # noqa: BLE001
        print("marshmallow._native import failed:", repr(exc))
        return
    print("marshmallow._native.AVAILABLE:", getattr(_native, "AVAILABLE", None))
    if hasattr(_native, "stats"):
        print("marshmallow._native.stats():", _native.stats())
    else:
        print("marshmallow._native.stats(): absent (engine not compiled for this interpreter)")
