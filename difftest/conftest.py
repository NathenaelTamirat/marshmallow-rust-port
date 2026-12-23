"""pytest configuration for the differential test-suite.

* (re)generates ``_ref/marshmallow_ref`` from the original sources when missing or stale
* puts ``difftest/`` and ``difftest/_ref`` on ``sys.path``
* registers ``--difftest-examples=N`` (Hypothesis ``max_examples``; default 200)
  and ``--difftest-random`` (disable ``derandomize`` -- combine with
  ``--hypothesis-seed=<int>`` for a reproducible random run)
"""

from __future__ import annotations

import importlib
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

# The native engine runs the first call of each Schema class on the Python path (tiering)
# and compiles from the second call. Most scenarios create a class and call it once, so in
# the default mode they would compare Python with Python. Unless the caller chose a mode,
# compile on the first call so every scenario exercises the native engine. Isolated child
# processes inherit this environment. Run with MARSHMALLOW_NATIVE_EAGER=0 to test tiering.
os.environ.setdefault("MARSHMALLOW_NATIVE_EAGER", "1")

sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "_ref"))

import make_ref  # noqa: E402

DEFAULT_EXAMPLES = int(os.environ.get("DIFFTEST_EXAMPLES", "200"))


def pytest_addoption(parser):
    group = parser.getgroup("difftest")
    group.addoption(
        "--difftest-examples",
        type=int,
        default=DEFAULT_EXAMPLES,
        help="Hypothesis max_examples for property-based differential tests (default %(default)s; "
        "use e.g. 5000 for nightly runs).",
    )
    group.addoption(
        "--difftest-random",
        action="store_true",
        default=False,
        help="Do not derandomize Hypothesis (pair with --hypothesis-seed for reproducibility).",
    )


def pytest_configure(config):
    make_ref.generate(quiet=True)
    # On a fresh checkout ``_ref`` did not exist yet when it was put on sys.path, so the
    # path finder cached it as missing. Drop that negative cache entry.
    importlib.invalidate_caches()
    config.addinivalue_line("markers", "slow: large payload / stress scenarios")
    try:
        from hypothesis import HealthCheck, settings
    except ImportError as exc:
        # Some pre-release interpreters cannot import Hypothesis (e.g. CPython 3.15.0a7). The
        # property tests are then not collected (run with --ignore=difftest/test_property.py);
        # every other module is independent of Hypothesis.
        config._difftest_no_hypothesis = repr(exc)
        return

    settings.register_profile(
        "difftest",
        max_examples=config.getoption("--difftest-examples"),
        derandomize=not config.getoption("--difftest-random"),
        deadline=None,
        database=None,
        print_blob=True,
        suppress_health_check=[
            HealthCheck.too_slow,
            HealthCheck.data_too_large,
            HealthCheck.filter_too_much,
            HealthCheck.large_base_example,
        ],
    )
    settings.load_profile("difftest")


def pytest_report_header(config):
    import harness

    port = harness.port_module()
    ref = harness.ref_module()
    native = sys.modules.get("marshmallow._native")
    try:
        import marshmallow._native as native  # noqa: F811
    except Exception:  # noqa: BLE001
        native = None
    stats = "absent"
    if native is not None:
        stats = "stats() available" if hasattr(native, "stats") else "no stats()"
    return [
        f"difftest: port={port.__file__}",
        f"difftest: ref ={ref.__file__}",
        f"difftest: marshmallow._native={'present' if native else 'absent'} ({stats})",
        f"difftest: hypothesis max_examples={config.getoption('--difftest-examples')} "
        f"derandomize={not config.getoption('--difftest-random')}"
        + (f" -- UNAVAILABLE: {config._difftest_no_hypothesis}" if hasattr(config, "_difftest_no_hypothesis") else ""),
    ]
