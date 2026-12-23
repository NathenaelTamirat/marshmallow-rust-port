# difftest — differential testing of the Rust port against original marshmallow

`difftest/` runs the **same scenario** with the original marshmallow 4.4.0 and with the
port, **in one process**, and asserts the observable behaviour is identical.

```
.venv/bin/python -m pytest difftest                 # full suite (~1 min)
.venv/bin/python -m pytest difftest -m "not slow"   # skip 100k-item / 1 MB payload tests
.venv/bin/python -m pytest difftest --difftest-examples=5000          # nightly: more Hypothesis examples
.venv/bin/python -m pytest difftest --difftest-random --hypothesis-seed=123   # explore new inputs, reproducibly
.venv/bin/python difftest/make_ref.py --force       # regenerate the reference package by hand
difftest/run_original_suite_against_ref.sh          # original tests/ against .venv-ref (original)
difftest/run_original_suite_against_ref.sh port     # original tests/ against .venv (the port)
.venv/bin/python difftest/native_usage_check.py     # prove the binding invokes Rust (needs _native.stats())
```

## How it works

* **`make_ref.py`** copies the original sources (`../marshmallow/src/marshmallow`, override
  with `MARSHMALLOW_REF_SRC`) to `_ref/marshmallow_ref/`, rewriting every *import statement*
  that names `marshmallow` to `marshmallow_ref` (token based; string literals such as
  error messages or the `<marshmallow.missing>` repr are untouched).  The rewrite is
  verified with `ast` (import count unchanged, every `marshmallow*` import mapped 1:1, no
  other text changed) and by importing the result in a clean interpreter and asserting
  that no `marshmallow.*` module was loaded.  `conftest.py` regenerates it automatically
  when the source tree or the script changes (sha256 stamp in `_ref/STAMP`).
* **`harness.py`** — `harness.assert_same(scenario, ...)` calls `scenario(m)` once with each
  implementation.  `m` exposes `m.Schema, m.fields, m.validate, m.ValidationError,
  m.EXCLUDE/INCLUDE/RAISE, m.missing, m.pre_load ... m.validates_schema, m.Context,
  m.utils, m.class_registry, m.error_store, m.orderedset, m.exceptions, m.decorators,
  m.schema, m.name` and `m.log` (a fresh list to record side effects such as hook order;
  `m.rec(...)` appends).  `m.capture(fn, *a)` captures a return value **or** exception so a
  scenario can check many operations.  Results are converted into a canonical tree and
  compared:
  * types by module-qualified name, `marshmallow_ref.*` mapped to `marshmallow.*` (a port
    object whose class lives elsewhere, e.g. `marshmallow._native`, is a difference);
  * dicts **including key order** and concrete dict class; `bool` ≠ `int`; floats by IEEE
    bit pattern (`-0.0`, `nan` sign); `Decimal` by `(sign, digits, exponent)`; datetimes by
    all fields incl. `fold` and the tzinfo's class/offset/name/key; sets order-insensitively,
    `OrderedSet` in order; user objects by class + `__dict__`; memory addresses (`0x…`) in
    strings are scrubbed;
  * `ValidationError`: `messages`, `valid_data`, `field_name`, `data`, `kwargs`, `args`,
    and the type of `__cause__`; other exceptions: type and `args` (deep-recursion tests
    compare only the type);
  * the side-effect log.
  A scenario whose **reference** run raises at top level fails as a *scenario bug*
  (otherwise a typo failing identically in both would pass vacuously).
* **Isolation** — scenarios that may overflow a native stack (`iso_deep_*`, depth 200 /
  1000 / 5000) run each implementation in its own child process (`compare_isolated`), so
  a port crash is reported as `crash` instead of killing the session.

### The one documented relaxation: order of *unknown* keys

`Schema._deserialize` iterates `set(data) - fields` (`schema.py:695`), so the order of
unknown keys in `RAISE` error dicts and in `INCLUDE` results depends on string hashing
(`PYTHONHASHSEED`) — an implementation detail.  The harness accepts a key reorder in a
dict **only if** (1) keys and per-key values are equal, (2) all non-unknown keys keep
exactly the same order, and (3) the unknown keys occupy exactly the same positions.  A key
counts as *unknown* only if, during the **reference** run, it was a key of a Mapping passed
to `Schema._deserialize` **and** is not the name/data_key/attribute of any bound field
(recorded by passive wrappers on `marshmallow_ref.Schema`).  Everything else — field
order, error order, hook order (alphabetical, `dir()` based), message text — is exact.
Self-tests prove the relaxation still rejects reordered known keys, moved unknown keys
and value differences.

## What is covered (files)

| file | content |
|---|---|
| `test_selftest.py` | harness self-tests: identical behaviour passes; injected differences of every compared kind are **detected** (values, key order, bool/int, float bits, Decimal exponent, tz class, dict class, exception type/args/cause, ValidationError fields, log order, sentinel, foreign module); monkeypatched port fields/validators/messages/dump are detected; isolated runner detects a port crash; property test detects an injected bug, shrinks it and writes a replayable regression file |
| `test_fields.py` | ~140 field factories (every built-in field kind × constructor options incl. generic options) × ~150 typical/adversarial values: dump (dict and object), load, validate, `deserialize`, `_serialize`, missing handling, many=True; constructor errors; public attributes and repr |
| `test_validators.py` | every validator × options/messages × ~210 inputs; validators inside fields/lists; ctor errors; `OneOf.options`; `And`; custom validator classes/callables; returning `False` does not fail; non-ValidationError exceptions |
| `test_schema_options.py` | required/allow_none/load_default/dump_default (values and callables), data_key/attribute (dotted, empty, collisions), only/exclude (dotted, Meta, invalid), load_only/dump_only (Meta/instance/dotted), partial (bool/collections/dotted/data_key), unknown (all modes × Meta × instance × load arg × Nested.unknown), many (Meta/instance/call/odd truthy values), index_errors, Meta formats/render_module/include/register/inheritance, custom OPTIONS_CLASS, from_dict, class registry (incl. duplicates), dict_class, handle_error, get_attribute, on_bind_field, schema error_messages, dump input kinds, many unknown keys |
| `test_hooks.py` | all decorators, pass_collection/pass_original/skip_on_field_errors, alphabetical ordering, kwargs received, errors raised from every hook type (str/list/dict/field_name/kwargs), `validates` on multiple fields/data_key/attribute/dump_only/nonexistent, inheritance/override, nested hooks, pre_load changing list length (zip strict vs zip_longest), dump(None, many=True) |
| `test_nested.py` | Nested via class/instance/registry name/lambda/dict/self-reference, Pluck, List/Tuple/Dict with valid_data propagation, unknown/partial propagation, only/exclude intersections, dotted load_only/dump_only, many overrides |
| `test_custom.py` | custom Field subclasses overriding `_serialize/_deserialize/_validate/deserialize/serialize/get_value/_validate_missing`, class-attribute-only subclasses, Method/Function fields, experimental Context (nesting, threads), Enum, Constant, Schema orchestration overrides, custom inner fields, `_bind_to_schema` |
| `test_mutation.py` | mutation **after** first use (plan caching): field flags, data_key/attribute, error_messages (replaced and in place), validators/pre_load/post_load lists in place, inner fields, fields/load_fields/dump_fields dicts, schema many/unknown/partial/dict_class/error_messages, class-level opts, monkeypatched get_attribute/handle_error/field methods, Boolean truthy sets, number options, nested schema mutation; repeated calls with varying many/partial/unknown; concurrent dump/load and first-use races in threads |
| `test_stress.py` | 2,000-field schema, 100k-item many load/dump, 100k-int lists / 50k-key dicts / 1 MB strings, depth 20/50 nesting, depth 200/1000/5000 isolated (exception type), unicode & lone surrogates in values and keys, odd error-message templates |
| `test_malformed.py` | every value type at top level of load/dump/validate (single & many), adversarial values per field, non-dict Mappings, objects raising in `__getattr__/__getitem__/__hash__/__eq__/__str__/__iter__/__len__`, int/float/str subclasses, extreme numbers (10**400, 5000-digit strings, overflowing timestamps), invalid UTF-8, generators/sets/strings where lists are expected, malformed partial/many/unknown arguments |
| `test_property.py` | Hypothesis: random schemas (field kinds/options/validators/nesting/Meta/hooks/ctor options) × generated data → load/load many/partial/validate/dump/dump many/dump object; leaf level: field methods, validators (fixed and random specs), `utils.*`, `merge_errors`/`ErrorStore`/`ValidationError` API, `OrderedSet` op sequences, `class_registry` op sequences |
| `test_regressions.py` | replays every `regressions/*.json`; codec round-trip test |
| `test_native_usage.py` | runs `native_usage_check.py`; **skipped** (reason printed) while `_native.stats()` does not exist |

## Seed policy and regressions

* Hypothesis profile `difftest` (registered in `conftest.py`): `derandomize=True`,
  `database=None`, `deadline=None`, `max_examples=--difftest-examples` (default 200, or
  env `DIFFTEST_EXAMPLES`).  Runs are therefore reproducible bit-for-bit.
* `--difftest-random` turns derandomize off; combine with `--hypothesis-seed=<int>` to
  reproduce a random run.
* When a property test fails, Hypothesis shrinks the case; the minimal case is written
  to `regressions/<kind>-<sha>.json` (tagged JSON, `codec.py`) together with the first
  diff report, and `test_regressions.py` replays it on every run from then on.
  **Never delete a regression file to make the suite green.**

## Policy

No scenario is marked `xfail`.  A genuine port-vs-reference difference must stay a red
test until the port is fixed (or the difference is accepted and documented in
`KNOWN_GAPS.md`, which still does not silence the test).
