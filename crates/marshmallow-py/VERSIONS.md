# marshmallow._native: supported interpreters

The original marshmallow 4.4.0 supports CPython 3.11 – 3.15 (pyproject classifiers, tox
`py311`–`py315`). The port installs and passes the full original test suite on all of them. The
native engine runs wherever that is technically sound; elsewhere the package runs the original
pure-Python implementation.

| Interpreter | `_native` builds | Native engine | Why |
|---|---|---|---|
| CPython 3.12 | yes | **active** | dict watchers + `_PyObject_LookupAttr` |
| CPython 3.13 | yes | **active** | dict watchers + public `PyObject_GetOptionalAttr` |
| CPython 3.14 | yes | **active** | same as 3.13 |
| CPython 3.15 (3.15.3) | yes | **active** | same as 3.13 (PyO3 0.30 supports 3.15) |
| CPython 3.15.0a7 (pre-release) | builds, but does not load | off | the binary references `PyType_FromSlots`, added to 3.15 after alpha 7; the import error selects the Python path |
| CPython 3.11 | yes (stub) | off | no dict watchers, see below |
| CPython 3.14t (free-threaded) | yes (stub) | off | the engine relies on the GIL, see below |
| CPython 3.13t (free-threaded) | **no** (PyO3 0.30 requires 3.14+ for free-threaded builds) | off | package source runs on the Python path |
| PyPy 3.11 | yes (stub) | off | the engine depends on CPython internals |

"Stub" means the extension module compiles and imports, but contains only `AVAILABLE = False`
and `UNAVAILABLE_REASON` (a human-readable explanation). `marshmallow.schema` then never calls
into it. The stub deliberately has no `stats()`: there are no native counters to report, and
tools such as `difftest/native_usage_check.py` treat the presence of `stats()` as "an engine
that must be used".

## How the decision is made

`build.rs` uses `pyo3-build-config` to emit PyO3's interpreter cfgs (`Py_3_12`, `Py_3_13`,
`PyPy`, `Py_GIL_DISABLED`, `Py_LIMITED_API`, ...) and sets the crate's own `ma_native` cfg only
for **GIL-enabled CPython >= 3.12 with the version-specific ABI**. Every engine module is
`#[cfg(ma_native)]`; without it `lib.rs` compiles the stub. The decision is therefore made at
compile time from the interpreter the extension is built for, and cannot be wrong at run time
(an extension built for one ABI cannot be loaded by another).

At import, `marshmallow/schema.py` (`_load_native`) uses the engine only if

1. `MARSHMALLOW_NATIVE` is not `"0"`,
2. `importlib.import_module("marshmallow._native")` succeeds — **any** exception
   (missing/incompatible binary, unresolved symbols, ...) selects the Python path,
3. `_native.AVAILABLE` is true, and
4. `_native._init(...)` succeeds (any exception selects the Python path).

The reason the engine is not in use is kept in `marshmallow.schema._NATIVE_UNAVAILABLE_REASON`
(None when it is in use). Regression tests: `python_tests_native/test_native_regressions.py`
(`test_package_works_when_native_import_fails`, `..._init_fails`, `test_native_disabled_by_env`,
`test_availability_flags_consistent`).

## Version-specific C API used by the engine

Audit of every `extern "C"` declaration and `pyo3::ffi` call in `src/`:

| API | Availability | Use |
|---|---|---|
| `PyDict_AddWatcher` (own `extern "C"`), `PyDict_Watch`, `PyDict_WatchEvent` values | CPython >= 3.12, not PyPy/GraalPy | plan invalidation (`watch.rs`); event numbering checked identical in the 3.12, 3.13, 3.14 and 3.15a7 headers |
| `PyType_GetDict` | CPython >= 3.12 | watching class `__dict__`s (`watch.rs`) |
| `_PyObject_LookupAttr` (own `extern "C"`) | private; exported on 3.12, removed from the headers in 3.13 | `lookup_attr` on 3.12 only (`#[cfg(not(Py_3_13))]`) |
| `PyObject_GetOptionalAttr` | public since 3.13 | `lookup_attr` on >= 3.13 (`#[cfg(Py_3_13)]`) |
| `PyException_GetContext`/`SetContext`/`SetCause`, `PyErr_SetObject`, `PyObject_Vectorcall`, `Py_EnterRecursiveCall`, type-check macros, `tp_getattro`/`tp_as_mapping`/`tp_as_sequence` reads | all supported CPython versions (version-specific ABI) | unchanged |

Version-dependent *behaviour* of CPython that the engine mirrors:

| Behaviour | Versions | Handling |
|---|---|---|
| `fromisoformat` rejects an empty fraction (`00:00:00.Z`, `2020-01-01T00:00:00.Z`) | 3.13.18+, 3.14.11+ (changed in patch releases; 3.13.12 and 3.14.3 accept it) | the native ISO parser (3.12 grammar) is used on 3.12 only (`cfg!(Py_3_13)`); from 3.13 on CPython parses |
| `time`/`datetime.fromisoformat` accept hour 24 (`24:00` -> 00:00 / next day) | >= 3.14 | CPython parses (see above) |
| `fromisoformat` rejects UTC offsets with minutes >= 60 (`-0060`) | >= 3.15 | CPython parses (see above) |
| `strptime`: `%z` matches an empty offset, new `%:z` | >= 3.15 | native strptime failures are re-done by CPython |

These were found by running `difftest` and the hypothesis fuzzers of `python_tests_native` on
3.14/3.15 and are covered by `test_strptime_matches_cpython_including_error_cause`,
`test_fromisoformat_matches_cpython_including_error_cause` and
`test_fromisoformat_offsets_match_cpython`. The empty-fraction change was found later by the same
fuzzer in CI (Linux, CPython 3.13.18 and 3.14.x) and is covered by
`test_fromisoformat_empty_fraction_matches_cpython`. A side effect on all versions: the `__cause__` of a
temporal parsing `ValidationError` is now CPython's own `ValueError` (same message).

Nothing else is version-dependent. PyO3 0.30.1 supports CPython 3.9 – 3.15 (3.15 as the newest
supported minor) and free-threaded CPython only from 3.14.

## CPython 3.11: pure-Python path (decision)

Plans (compiled snapshots of a schema's fields, hooks and options) must be invalidated as soon as
anything they snapshotted changes. On >= 3.12 this is done exactly by dict watchers
(`watch.rs`): every dict a plan read from is watched and a mutation invalidates the dependent
plans (with key filters, e.g. Nested's lazy `_schema` cache and the lazy tag insertion into
`_hooks` do not invalidate).

3.11 has no dict watchers. The only alternative that would be provably correct is snapshot
comparison of PEP 509 dict version tags (`ma_version_tag`, still maintained by 3.11): record
`(dict, version)` for every dependency at compile time and compare them before every use. It was
rejected:

* **cost on every call** — a plan depends on dozens of dicts (schema `__dict__`, `fields`,
  `load_fields`, `dump_fields`, `declared_fields`, `_hooks`, every field `__dict__`, every class
  `__dict__` along each MRO, `SchemaOpts.__dict__`, validator dicts, module dicts); all of them
  would have to be compared on every `dump`/`load` and on every nested schema use, and again
  after every user callback (the mid-call re-validation the engine does after hooks, custom
  fields and validators). That erases a large part of the native speed-up;
* **no key filters** — a version tag changes on *any* mutation, so the lazy `_hooks[tag]`
  insertion done by every first dump/load and Nested's `_schema` caching would invalidate plans
  that are in fact still valid; correctness would hold but plans would be recompiled far more
  often;
* **a second invalidation mechanism** used on exactly one (security-fix-only) Python version
  doubles the correctness-critical surface for little benefit; `ma_version_tag` is a private
  struct field (deprecated in 3.12, repurposed in 3.14).

So on 3.11 `_native` is built as the stub and the original Python implementation runs. The
package and all 1198 original tests work on 3.11.

## Free-threaded CPython (3.13t / 3.14t): pure-Python path (decision)

The engine is only sound with a GIL:

* its global state — the plan side table and the interned-string cache (`GilCell`: unlocked,
  serialised only by the GIL), the class-info caches and the watch registry (mutex-protected,
  but read-then-act sequences such as "plan is valid → use it" assume no other thread mutates
  Python objects in between) — would race;
* dict-watcher callbacks would run concurrently with plan execution on other threads, so
  "check the plan's flag, then use the snapshotted objects" is no longer atomic with respect to
  mutations;
* several fast paths use borrowed references and read type slots / dict contents without
  per-object critical sections (`Py_BEGIN_CRITICAL_SECTION`), which free-threaded builds require.

The `stats()` counters are atomics and would be fine, but the rest would need a redesign
(per-object locking, `PyDict_GetItemRef` everywhere, thread-safe plan publication). Therefore
`ma_native` is never set for `Py_GIL_DISABLED` builds. On **3.14t** the stub is built and
declares `gil_used = false` (it holds no state), so importing it does not re-enable the GIL.
On **3.13t** PyO3 0.30 refuses to build at all (free-threaded support starts at 3.14), so
`maturin develop` cannot install the package there; the package source itself runs on 3.13t
(without any extension, `from marshmallow import _native` fails and the Python path is used),
which is how it was tested (see below).

## PyPy: pure-Python path (decision)

The engine depends on CPython-only machinery (dict watchers, `PyType_GetDict`, type-slot reads,
CPython object layout and reference semantics through cpyext would also make it slower than
PyPy's JIT running the Python code). `ma_native` is never set for PyPy; the stub builds, imports
and reports `AVAILABLE = False`.

## Plan cache and memory

Plans are kept in a native side table keyed by the schema instance (no slot, no `__dict__` key:
both are observable). Because the GC cannot see the table's references, the table releases
entries itself from a `gc.callbacks` hook: entries not used since the previous collection are
released at every generation-0/1 collection, all entries at every full collection
(`gc.collect()`), and the table is capped at 512 entries. See the comment in `src/engine.rs`.

**First-use tiering (cold start).** Compiling a plan costs about as much as one Python-path
call, so the first top-level `dump`/`load`/`validate` of a schema *class* runs on the Python path
(the original implementation) and only records the class; later calls on any instance of that
class compile and use plans. The classes are remembered through weak references (nothing is kept
alive; dead entries are pruned at each collection; above 4096 live classes new classes compile
directly instead of evicting). `stats()["first_use_python"]` counts the deferred calls.
`MARSHMALLOW_NATIVE_EAGER=1` (or `marshmallow._native.set_eager(True)`) compiles on the first call
instead; `python_tests_native/conftest.py` uses it so that single-call tests exercise the engine.

## Test matrix

Final results (macOS arm64, 2026-12-22): `TEST_LOGS/75_python_version_matrix.log`, produced by
`scripts/run_version_matrix.sh`, with every step's log in `TEST_LOGS/versions/`. The columns are:
- "orig": the copied original suite `tests/` (1198 tests), in the engine's default (tiered) mode,
  with `MARSHMALLOW_NATIVE_EAGER=1`, and with `MARSHMALLOW_NATIVE=0`;
- "ptn": `python_tests_native`;
- "difftest": the differential suite in eager mode (its default) and in tiered mode.

| Interpreter | build | engine | orig tiered / eager / off | ptn | difftest eager / tiered |
|---|---|---|---|---|---|
| CPython 3.12.13 (`.venv`, `TEST_LOGS/40–46`, `23`, `27`) | ok | active | 1198 / 1198 / 1198 passed | 188 passed | 813 / 813 passed, 1 skipped |
| CPython 3.13.12 | ok | active | 1198 / 1198 / 1198 passed | 188 passed | 813 / 813 passed, 1 skipped |
| CPython 3.14.3 | ok | active | 1198 / 1198 / 1198 passed | 188 passed | 813 / 813 passed, 1 skipped |
| CPython 3.15.3 | ok | active | 1198 / 1198 / 1198 passed | 188 passed | 813 / 813 passed, 1 skipped |
| CPython 3.15.0a7 | ok (does not load) | off | 1198 / 1198 / 1198 passed | 6 passed, 78 skipped ¹ | 802 / 802 passed, 2 skipped ¹ |
| CPython 3.11.15 | stub | off | 1198 / 1198 / 1198 passed | 6 passed, 182 skipped | 812 / 812 passed, 2 skipped |
| CPython 3.14.3t | stub | off | 1198 / 1198 / 1198 passed | 6 passed, 182 skipped | 812 / 812 passed, 2 skipped |
| CPython 3.13.12t | no build | off | 1198 / 1198 / 1198 passed | 6 passed, 182 skipped | 812 / 812 passed, 2 skipped |
| PyPy 3.11.15 | stub | off | 1198 / 1198 / 1198 passed | 6 passed, 182 skipped | 812 / 812 passed, 2 skipped |

¹ Hypothesis cannot be imported on 3.15.0a7, so the property tests (`difftest/test_property.py`,
`difftest/test_regressions.py`) and `python_tests_native/test_native.py` are not collected there.

Notes on the table:
- **Extra skips without the engine.** The `python_tests_native` skips need the engine. The extra
  difftest skip is the native-usage check ("native stats unavailable").
- **Free-threaded builds.** 3.13t and 3.14t were also checked to keep the GIL disabled after
  `import marshmallow`.

Reproduction:

```
uv python install 3.11 3.13 3.14 3.15 cpython-3.13.12+freethreaded cpython-3.14.3+freethreaded pypy-3.11
uv venv --python <interp> .venvs/<name>
uv pip install --python .venvs/<name>/bin/python maturin==1.16.0 pytest==9.2.0 simplejson hypothesis
env -u VIRTUAL_ENV PYO3_PYTHON=$PWD/.venvs/<name>/bin/python CARGO_TARGET_DIR=target/<name> \
  .venvs/<name>/bin/maturin build --release -i $PWD/.venvs/<name>/bin/python -o wheels/<name>
uv pip install --python .venvs/<name>/bin/python --no-deps --reinstall wheels/<name>/*.whl
PYTHONPATH=python_tests_native .venvs/<name>/bin/python -m pytest -q -p no:cacheprovider -p native_stats_plugin tests
MARSHMALLOW_NATIVE=0 .venvs/<name>/bin/python -m pytest -q -p no:cacheprovider tests
.venvs/<name>/bin/python -m pytest -q -p no:cacheprovider python_tests_native
.venvs/<name>/bin/python -m pytest -q -p no:cacheprovider difftest
```

Notes: `maturin develop` is avoided because it also installs the pyproject's `dev` dependency
group (tox, mypy, pre-commit, ...) into the target venv; `PYO3_PYTHON` overrides the default
pinned in `.cargo/config.toml`. The difftest self-check `test_ref_and_port_are_distinct_packages`
expects the port to be imported from `python/marshmallow` and therefore fails for a wheel
installed into site-packages (environment, not behaviour).
On 3.15.0a7 the published `simplejson` wheel's C speedups fail to load ("unknown slot ID 85")
and its source build fails, so the venv uses simplejson's pure-Python mode (the `_speedups`
binary was removed from that venv; test dependency only). On 3.13t, `hypothesis` 6.177.1 (which
itself contains a PyO3 extension) cannot be built either; the venv uses the newest binary wheel
(6.155.7).
