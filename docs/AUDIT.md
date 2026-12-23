# AUDIT — original marshmallow 4.4.0 (reference for the Rust port)

This document is the behavioural specification that the Rust port (`crates/*`, `python/marshmallow`)
is verified against. It was produced by reading every line of the original source, executing probes
against the original package with the reference interpreter, and generating machine inventories.

| Artefact | Purpose |
|---|---|
| `docs/inventory/gen_inventory.py` | AST + `inspect` inventory generator (re-runnable, self-checking) |
| `docs/inventory/python_inventory.json` / `.csv` | 513 inventoried symbols with file:line, signature, docstring, test references |
| `docs/inventory/import_graph.json` / `.mmd` | generated module dependency graph |
| `docs/inventory/test_inventory.csv`, `tests_collected.txt` | 654 test functions (AST), 1198 collected pytest node ids |
| `docs/inventory/behaviour_features.py` | hand-curated behavioural feature catalogue (input to the matrix) |
| `docs/inventory/gen_matrix.py` | builds `FEATURE_PARITY_MATRIX.csv` from the inventory + features |
| `FEATURE_PARITY_MATRIX.csv` (root) | 789 rows = 513 inventory items (`PY-xxxx`) + 276 behavioural features (`FEAT-xxxx`); all `UNTESTED` |

Reproduce: `"<root>/.venv-ref/bin/python" docs/inventory/gen_inventory.py && "<root>/.venv-ref/bin/python" docs/inventory/gen_matrix.py`
(`gen_inventory.py` exits 1 if the AST inventory and the runtime introspection disagree).

All `file:line` references below are relative to the original repository
`../marshmallow` (paths `src/marshmallow/...`) at the audited commit.

---

## 1. Repository facts

| Fact | Value | Evidence |
|---|---|---|
| Upstream | github.com/marshmallow-code/marshmallow | `pyproject.toml [project.urls]` |
| Commit | `91094c2c2ce05ac4a1a3f8d4748843e6c928d3a4` ("Update CHANGELOG", 2026-12-19T23:15:37+01:00) | `git log -1`, `docs/ORIGINAL_COMMIT.txt` |
| Branch | `dev` (tracking `origin/dev`) | `git branch` |
| Version | 4.4.0 | `pyproject.toml` |
| License | MIT ("Copyright Steven Loria and contributors"); `NOTICE` credits code adapted from Django (BSD-3) — the URL/e-mail regexes in `validate.py` | `LICENSE`, `NOTICE` |
| Runtime dependencies | **none** (`dependencies = []`) — stdlib only | `pyproject.toml` |
| Python | `requires-python = ">=3.11"`; classifiers 3.11–3.15 | `pyproject.toml` |
| Build backend | `flit_core>=4,<5` (`flit_core.buildapi`); sdist also ships docs/, tests/, CHANGELOG.rst, SECURITY.md, NOTICE, tox.ini | `pyproject.toml [build-system]`, `[tool.flit.sdist]` |
| Dependency groups | tests: `pytest`, `simplejson`; docs: `autodocsumm, furo, sphinx-copybutton, sphinx-issues, sphinx>=8.1, sphinxext-opengraph`; lint: `pre-commit>=3.5,<5`; mypy: `mypy>=1.14.1, types-simplejson`; dev = tests+lint+mypy+`tox`,`tox-uv` | `pyproject.toml [dependency-groups]` |
| tox envs | `lint` (pre-commit), `mypy`, `py311…py315` (pytest), `docs` (sphinx-build); dev-only: `docs-serve`, `readme-serve`, `benchmark` (`python performance/benchmark.py --iterations=100 --repeat=3`) | `tox.ini` |
| CI | `.github/workflows/build-release.yml`: tests matrix {3.11→py311, 3.15→py315, mypy}, `uv build` + `twine check --strict`, lint on tags, PyPI trusted publishing on tags. `.github/workflows/enforce-issue-assignment.yml`: closes PRs from non-members not assigned to the referenced issue (repo-governance, no product behaviour). pre-commit.ci (ruff, ruff-format, check-jsonschema, zizmor, blacken-docs, uv-lock). ReadTheDocs (`.readthedocs.yml`, Python 3.14, PDF). Renovate (`renovate.json`). | files listed |
| Lint/type config | ruff `select=["ALL"]` with ignores; mypy over `src`, `tests`, `examples` | `pyproject.toml [tool.ruff]`, `[tool.mypy]` |
| pytest config | `norecursedirs = ... tests/mypy_test_cases` | `pyproject.toml [tool.pytest.ini_options]` |
| Reference run | CPython 3.12.13, Apple M4, macOS 25.3; env: marshmallow 4.4.0 (editable from `../marshmallow/src`), pytest 9.2.0, simplejson 4.3.0, iniconfig, packaging, pluggy, Pygments. `pytest tests` → **1198 passed** (0.66 s) | executed during this audit |

## 2. Directory structure (original repository)

```
marshmallow/
├── src/marshmallow/            (5 043 lines of Python, 14 modules + py.typed)
│   ├── __init__.py        30   public re-exports (__all__)
│   ├── schema.py        1253   SchemaMeta, SchemaOpts, Schema (+ BaseSchema alias)
│   ├── fields.py        2149   Field and 33 concrete/abstract field classes + 4 aliases
│   ├── validate.py       708   Validator ABC + 13 validators
│   ├── decorators.py     254   pre/post dump/load, validates, validates_schema, set_hook
│   ├── utils.py          161   value access (get_value/set_value), type predicates, timestamps
│   ├── error_store.py     71   ErrorStore, merge_errors, copy_containers  (private API)
│   ├── exceptions.py      70   MarshmallowError, ValidationError, RegistryError, ...
│   ├── class_registry.py 103   string → Schema class registry           (private API)
│   ├── orderedset.py      89   OrderedSet (Hettinger recipe, MutableSet)
│   ├── constants.py       25   EXCLUDE / INCLUDE / RAISE, `missing` singleton
│   ├── types.py           54   typing aliases + Protocols (provisional, typing only)
│   ├── py.typed                PEP 561 marker
│   └── experimental/
│       ├── __init__.py     5   docstring only
│       └── context.py     71   Context (contextvars-based context manager)
├── tests/              10 156 lines; 12 test modules, base.py (fixtures/models/schemas),
│                       conftest.py, foo_serializer.py (registry test helper),
│                       mypy_test_cases/ (3 files, type-checked only, not collected by pytest)
├── docs/               Sphinx sources (30 entries: guides, API pages, changelog, examples, extending/)
├── examples/           flask_example.py, inflection_example.py, package_json_example.py (+ JSON inputs)
├── performance/benchmark.py   timeit/cProfile benchmark (nested Quote/Author dump)
├── pyproject.toml, tox.ini, uv.lock, .pre-commit-config.yaml, .readthedocs.yml, renovate.json
├── README.rst, CHANGELOG.rst, AUTHORS.rst, RELEASING.md, SECURITY.md, LICENSE, NOTICE
└── .github/ (FUNDING.yml, workflows/build-release.yml, workflows/enforce-issue-assignment.yml)
```

## 3. Inventory summary (generated)

`gen_inventory.py` walks every module with `ast`, resolves each symbol at runtime for its
`inspect.signature`, cross-checks against `inspect` introspection (classes, functions and every
non-boilerplate entry of each class `__dict__`, nested classes included, name-mangling undone),
and greps `tests/` for references. Result: **513 items, cross-check clean.**

| kind | count | kind | count |
|---|---|---|---|
| method | 188 | type_alias | 7 |
| class_attribute | 100 | overload (typing stubs) | 6 |
| class (incl. nested `Schema.Meta`, `URL.RegexMemoizer`) | 65 | property | 6 |
| class_annotation (annotation-only) | 37 | staticmethod | 6 |
| function | 30 | alias (`Str`, `Bool`, `Int`, `URL`, `BaseSchema`) | 5 |
| module_constant | 16 | classmethod | 3 |
| reexport (`marshmallow/__init__`) | 14 | runtime_attribute (`Schema.opts` set by SchemaMeta; `OrderedSet.__hash__ = None`) | 2 |
| module | 14 | package_data (`py.typed`) | 1 |
| typevar | 12 | main_block (`orderedset.py` demo) | 1 |

Per module (inspect / inventory agree): fields 35 classes, 162 class members; validate 14 / 75;
schema 4 / 39 (+2 functions); orderedset 1 / 11; utils 16 functions; decorators 7 functions + 1 class;
exceptions 5 classes; error_store 1 class + 2 functions; class_registry 2 functions; constants 1 class;
types 2 Protocols; experimental.context 1 class. 202 items are never referenced by name in `tests/`
(mostly private helpers exercised indirectly); see `test_ref_count` in the CSV.

## 4. Module dependency map (generated: `docs/inventory/import_graph.mmd`)

```mermaid
graph LR
  init[marshmallow] --> constants & decorators & exceptions & fields & schema
  class_registry --> exceptions
  error_store --> exceptions
  utils --> constants
  validate --> exceptions
  fields --> class_registry & constants & exceptions & types & utils & validate
  fields -. "deferred import inside Nested.schema" .-> schema
  schema --> class_registry & constants & decorators & error_store & exceptions & fields & orderedset & types & utils
  validate -. TYPE_CHECKING .-> types
  class_registry -. TYPE_CHECKING .-> init
```

| module | internal deps | stdlib deps |
|---|---|---|
| `marshmallow` | constants, decorators, exceptions, fields, schema | — |
| `schema` | class_registry, constants, decorators, error_store, exceptions, fields, orderedset, types, utils | abc, collections, collections.abc, copy, datetime, decimal, functools, inspect, ipaddress, itertools, json, operator, typing, uuid |
| `fields` | class_registry, constants, exceptions, types, utils, validate; `schema` deferred (circular) | abc, collections, collections.abc, copy, datetime, decimal, email.utils, enum, ipaddress, math, numbers, typing, uuid |
| `validate` | exceptions | abc, operator, re, typing |
| `utils` | constants | collections.abc, datetime, inspect, typing |
| `decorators` | — | collections, functools, typing |
| `error_store` | exceptions | — |
| `class_registry` | exceptions | typing |
| `exceptions`, `constants`, `types` | — | typing |
| `orderedset` | — | collections.abc |
| `experimental.context` | — | contextlib, contextvars, typing |

Cycle: `schema → fields` at import time, `fields → schema` only lazily inside `Nested.schema`
(`fields.py:559`). The port must keep `fields` importable without `schema`.

## 5. Module-by-module responsibilities

* **constants** — `EXCLUDE="exclude"`, `INCLUDE="include"`, `RAISE="raise"` (plain strings, compared with
  `==`/`!=`), and `missing`, the only `_Missing` instance: falsy (`__bool__`→False, `__len__`→0),
  `copy`/`deepcopy` return itself, `repr` = `<marshmallow.missing>` (`constants.py:8-25`). Identity
  (`is missing`) is used everywhere; the port must share the very same object.
* **exceptions** — see §11.
* **utils** — see §14.
* **orderedset** — insertion-ordered `MutableSet` (doubly linked list + dict). `__eq__` is order
  sensitive only against another OrderedSet; defining `__eq__` sets `__hash__ = None` (unhashable).
  Set algebra comes from `collections.abc.Set`: `a | b` = a's order then b's new items; `a - b` keeps
  a's order; **`a & b` iterates `b`** (result in b's order), whereas `a &= b` keeps a's order
  (`MutableSet.__iand__` discards). These orders decide field order (§7.2, §9).
* **decorators** — hook registration only (§13).
* **error_store** — error accumulation and merging (§10).
* **class_registry** — module-global `_registry: dict[str, list[type]]` (§12).
* **validate** — validators (§9).
* **fields** — field types (§8).
* **schema** — metaclass, options, orchestration of dump/load/validate (§6–7).
* **types** — `TypeAlias`es (`StrSequenceOrSet`, `Validator`, `ErrorMessageValue`, `ErrorMessages`,
  `UnknownOption`, `PreLoadCallable`, `PostLoadCallable`, TypeVar `T`) and Protocols `SchemaValidator`,
  `RenderModule`. No runtime behaviour (see §17).
* **experimental.context** — `Context` (§15).

---

## 6. Schema class creation (`SchemaMeta`, `schema.py:89-199`)

1. `SchemaMeta.__new__(mcs, name, bases, attrs)` (`:101`):
   * `cls_fields = _get_fields(attrs)` (`:46`): iterates the class body **in definition order**;
     a `Field` *class* (not instance) raises
     `TypeError('Field for "x" must be declared as a Field instance, not a class. Did you mean "fields.String()"?')`;
     `Field` instances are collected.
   * Field names are **deleted from `attrs`** before `type.__new__` (fields never shadow
     Schema methods; class-attribute access falls through to parents).
   * `inherited_fields = _get_fields_by_mro(klass)` (`:66`): for each base in `mro[:0:-1]`
     (reverse MRO, excluding the class itself) takes `base._declared_fields` if present, else scans
     `base.__dict__` for Field instances (so plain mixins can contribute fields —
     `test_inherit_fields_from_non_schema_subclass`). Lists are concatenated (duplicates kept).
   * `klass.opts = klass.OPTIONS_CLASS(klass.Meta)` — `klass.Meta` is resolved by **normal attribute
     lookup**, so a subclass without its own `Meta` inherits the parent's `Meta` wholesale, while a
     subclass that defines `Meta` gets **no** parent options unless its `Meta` subclasses the parent's
     (probe: child `Meta(dateformat=...)` of a parent with `many=True` → `opts.many is False`).
   * `cls_fields += list(opts.include.items())` — `Meta.include` fields come after declared fields
     (`test_included_fields_ordered_after_declared_fields`) and are inherited
     (`test_added_fields_are_inherited`).
   * `klass._declared_fields = mcs.get_declared_fields(klass=, cls_fields=, inherited_fields=, dict_cls=dict)`
     which returns `dict_cls(inherited_fields + cls_fields)`: **key position = first occurrence,
     value = last occurrence** ⇒ a subclass overriding a parent field keeps the parent's position
     (probe: `P(a,b)`, `C(P)(a=Str, c)` → order `a(String), b, c`).
2. `SchemaMeta.__init__` (`:152`): if `name` truthy and `opts.register` → `class_registry.register(name, cls)`
   (the base `Schema` itself is registered); then `cls._hooks = cls.resolve_hooks()`.
3. `resolve_hooks` (`:158`): iterates **`dir(cls)` — alphabetical order** — for each name finds the raw
   descriptor in the first MRO class whose `__dict__` has it, reads `__marshmallow_hook__`
   (`{tag: [(many, kwargs), ...]}`) and appends `(attr_name, many, kwargs)` to `hooks[tag]`
   (`defaultdict(list)`). Consequences: hooks of one tag run in alphabetical order of method name
   (probe: `zzz`/`aaa` post_load → `aaa` first); overriding a decorated method with an undecorated
   one in a subclass removes the hook; one method may carry several tags; decorating twice with the
   same tag registers it twice.
4. `SchemaOpts.__init__(meta)` (`:205`) defaults: `fields=()` (must be list/tuple else
   `ValueError("`fields` option must be a list or tuple.")`), `exclude=()` (list/tuple else
   `ValueError("`exclude` must be a list or tuple.")`), `dateformat/datetimeformat/timeformat=None`,
   `render_module=json`, `index_errors=True`, `include={}`, `load_only=()`, `dump_only=()`,
   `unknown=RAISE` (**not validated** — any other string behaves like EXCLUDE, probe), `register=True`,
   `many=False`. Unknown `Meta` attributes (e.g. documented-but-unimplemented `additional`, removed
   `ordered`) are silently ignored (`test_only_bounded_by_additional`).
5. `Schema.from_dict(fields, *, name="GeneratedSchema")` (`:454`): `Meta = type("GeneratedMeta",
   (cls.Meta,), {"register": False})`; returns `type(name, (cls,), {**fields, "Meta": Meta})`.
   Generated classes are not registered (`TestFromDict`), inherit `cls.Meta` options.

## 7. Schema instance pipelines

### 7.1 Instantiation (`Schema.__init__`, `schema.py:408`)

Keyword-only: `only=None, exclude=(), many=None, load_only=(), dump_only=(), partial=None, unknown=None`.

1. `only` (if not None) and `exclude` must satisfy `utils.is_collection` (strings rejected →
   `StringNotCollectionError('"only" should be a list of strings')` / `'"exclude" ...'`; sets,
   tuples, generators accepted).
2. `self.declared_fields = copy.deepcopy(self._declared_fields)` — `Field.__deepcopy__` is
   `copy.copy` ⇒ per-instance **shallow** field copies (mutable attributes such as `validators`,
   `error_messages`, `metadata` remain shared with the class-level field).
3. `many = opts.many if many is None else many`; `exclude = set(opts.exclude) | set(exclude)` (union);
   `load_only = set(load_only) or set(opts.load_only)` and same for `dump_only` (**instance argument
   replaces Meta**, no union); `partial` stored as given; `unknown = opts.unknown if None`.
4. `_normalize_nested_options()` (`:946`): if `only` is not None → `__apply_nested_option("only",
   only, "intersection")` then `only = set_class(name.split(".",1)[0] for name in only)`; if `exclude`
   truthy → `__apply_nested_option("exclude", exclude, "union")` then `exclude = set_class(names
   without ".")`. `__apply_nested_option` (`:963`) groups dotted names by parent, builds
   `set_class(children)`, combines with the declared field's existing option (`|=` for exclude,
   `&=` for only — **only if the existing option is truthy**) and `setattr`s it on the field copy.
   An undeclared dotted parent raises a bare `KeyError('nope')` (probe). It works on any field
   exposing the attribute: `Nested`, and `List`/`Dict` whose inner is Nested (they mirror
   `only`/`exclude`); on `Tuple` it sets an unused attribute ⇒ dotted only/exclude through `Tuple`
   is silently ignored (probe) while `load_only/dump_only` still reach tuple elements via the root.
   When `exclude` is empty it stays a plain `set()`.
5. `_init_fields()` (`:982`):
   * available = `set_class(opts.fields)` if `Meta.fields` else `set_class(declared_fields.keys())`.
   * if `only is not None`: `field_names = set_class(only)` (**order of `only`**), invalid |= only −
     available; else field_names = available.
   * if `exclude`: `field_names -= exclude`; invalid |= exclude − available.
   * invalid → `ValueError(f"Invalid fields for {self}: {invalid}.")` e.g.
     `Invalid fields for <O(many=False)>: OrderedSet(['zz']).` (note: `{self}` is the repr; a field in
     `Meta.fields` but not declared surfaces later as `KeyError` — `test_meta_field_not_on_obj_raises_attribute_error`
     expects ValueError mentioning `'notfound'` from exclude).
   * for each name: `field_obj = declared_fields[name]` (`KeyError` if `Meta.fields` lists an
     undeclared name), `_bind_field(name, field_obj)`.
   * `load_fields` = fields with `not dump_only`; `dump_fields` = fields with `not load_only`
     (both `dict_class`).
   * collision checks: duplicate dump keys (`data_key or name`) →
     `ValueError("The data_key argument for one or more fields collides with another field's name or data_key argument. Check the following field names and data_key arguments: [...]")`;
     duplicate load attributes (`attribute or name`) → analogous message with "attribute"
     (`test_data_key_collision`, `test_attribute_collision`).
6. `_bind_field(name, field)` (`:1062`): sets `field.load_only=True` / `dump_only=True` when the name is
   in the schema's sets, calls `field._bind_to_schema(name, self)` then `self.on_bind_field(name, field)`.
   A `TypeError` inside binding is not swallowed (`test_bind_field_does_not_swallow_typeerror`).
7. Error messages (`:443`): `{}` ← `_default_error_messages` (`type: "Invalid input type."`,
   `unknown: "Unknown field."`) ← each class's `error_messages` in reversed MRO ← `self.error_messages`;
   stored on the instance (`test_custom_error_messages_with_inheritance`).
8. `__repr__` → `<ClassName(many=False)>`.

### 7.2 Field binding (`Field._bind_to_schema`, `fields.py:391`)

`parent = parent or given; name = name or field_name; root = root or (parent.root if parent is a
Field else parent)` — first binding wins. Overrides: `List` (`:757`) deep-copies `inner`, binds it
with parent=List, re-applies `only/exclude` to a Nested inner; `Tuple` (`:835`) deep-copies & binds
every element; `Mapping` (`:1646`) deep-copies/binds `value_field` and `key_field`, re-applies
only/exclude to Nested values; `_TemporalField` (`:1263`) sets
`format = format or getattr(root.opts, SCHEMA_OPTS_VAR_NAME) or DEFAULT_FORMAT` (`dateformat`,
`datetimeformat`, `timeformat`; inner fields of List/Tuple get the root's format —
`test_datetime_list_inner_format`); `Method` (`:2031`) resolves `getattr(parent, name)` through
`utils.callable_or_raise` **before** calling super (non-callable → `TypeError("Object ... is not callable.")`,
missing method → `AttributeError`).

### 7.3 Dump pipeline (`Schema.dump`, `schema.py:548`)

```
dump(obj, many=None):
  many = self.many if many is None else bool(many)
  if hooks[pre_dump]:  obj' = _invoke_dump_processors(PRE_DUMP, obj, many, original_data=obj)
  result = _serialize(obj', many)
  if hooks[post_dump]: result = _invoke_dump_processors(POST_DUMP, result, many, original_data=obj)
```
* `_serialize(obj, many)` (`:530`): if `many and obj is not None` → `[self._serialize(d) for d in obj]`
  (any iterable: generators, `islice`, sets — `test_serializing_generator`, `test_serializing_slice`).
  Otherwise builds `dict_class()`; for each `dump_fields` item: `value = field.serialize(attr_name,
  obj, accessor=self.get_attribute)`; skipped when `value is missing`; key = `data_key if not None
  else attr_name` (`data_key=""` is honoured). `dump(None, many=True)` therefore serialises `None` as
  a single object → `{}`-like dict of fields with dump_default (probe).
* **No validation on dump**; exceptions from fields/accessors propagate unchanged (e.g.
  `Integer` dumping `"x"` raises `ValueError`; `AttributeError` from `Function`/`Method` is not
  swallowed — `test_function_field_does_not_swallow_attribute_error`).
* `_invoke_dump_processors` runs `pass_collection=False` processors first, then `pass_collection=True`
  (so envelopes are added last).
* `dumps(obj, *args, many=None, **kwargs)` = `opts.render_module.dumps(self.dump(obj, many=many), *args, **kwargs)`.
* `Field.serialize(attr, obj, accessor=None, **kwargs)` (`fields.py:302`): if `_CHECK_ATTRIBUTE`:
  `value = self.get_value(obj, attr, accessor)`; if missing → `dump_default()` if callable else
  `dump_default`; if still missing → return `missing` (field omitted). If `_CHECK_ATTRIBUTE` is False
  (`Method`, `Function`, `Constant`) value is `None` and `dump_default` is **not** consulted.
  Then `self._serialize(value, attr, obj, **kwargs)`.
* `Field.get_value(obj, attr, accessor=None, default=missing)`: key = `self.attribute` if set else
  `attr`; `accessor(obj, key, default)` (default accessor `utils.get_value`; `Schema.get_attribute`
  is passed by the schema and is overridable — `TestGetAttribute`).

### 7.4 Load pipeline (`Schema.load` → `_do_load`, `schema.py:707, 842`)

```
_do_load(data, many=None, partial=None, unknown=None, postprocess=True):
  error_store = ErrorStore(); errors = {}
  many = self.many if many is None else bool(many)
  unknown = self.unknown if unknown is None else unknown
  partial = self.partial if partial is None else partial
  if hooks[pre_load]:
      try: data' = _invoke_load_processors(PRE_LOAD, data, many, original_data=data, partial, unknown)
      except ValidationError as err: errors = err.normalized_messages(); result = None
  if not errors:
      result = _deserialize(data', error_store, many, partial, unknown)
      _invoke_field_validators(error_store, data=result, many)
      if hooks[validates_schema]:
          field_errors = bool(error_store.errors)
          _invoke_schema_validators(pass_collection=True,  ...field_errors)
          _invoke_schema_validators(pass_collection=False, ...field_errors)
      errors = error_store.errors
      if not errors and postprocess and hooks[post_load]:
          try: result = _invoke_load_processors(POST_LOAD, result, many, original_data=data, partial, unknown)
          except ValidationError as err: errors = err.normalized_messages()
  if errors:
      exc = ValidationError(errors, data=data, valid_data=result)
      self.handle_error(exc, data, many=many, partial=partial)   # unknown NOT passed
      raise exc
  return result
```
* `loads(s, /, *, many, partial, unknown, **kwargs)` → `opts.render_module.loads(s, **kwargs)` then `load`.
* `_invoke_load_processors` runs `pass_collection=True` first, then per-item (inverse of dump).
* **`_deserialize`** (`:597`): `index = index if opts.index_errors else None`.
  * many: non-sequence (`is_sequence_but_not_string`) → store `[error_messages["type"]]` under
    `_schema` (at `index`) and return `[]`; else recurse per item with `index=idx`.
  * single: non-`Mapping` → store type error under `_schema`; return empty `dict_class()`.
  * per `load_fields` item (declaration order): `field_name = data_key or attr_name`;
    `raw = data.get(field_name, missing)`; if missing and (`partial is True` or
    (partial is a collection and `attr_name in partial`)) → skip. Kwargs: partial collection →
    `partial=[f[len(prefix):] for f in partial if f.startswith(attr_name + ".")]` (always set, may be
    `[]`, which then **overrides a nested schema's own `partial`**); `partial` not None → passed as is;
    None → not passed. Every field receives the kwarg (Field ignores it via `**kwargs`; List/Tuple/
    Dict forward it to inner fields — `test_*_nested_partial_propagated_to_nested`).
  * value via `_call_and_store(getter, raw, field_name=data_key-or-name, error_store, index)`:
    on `ValidationError` stores `error.messages` under the **data key** and returns
    `error.valid_data or missing` (falsy valid data such as `{}`/`[]` counts as missing).
  * non-missing values: `set_value(ret, field.attribute or attr_name, value)` (dotted attribute →
    nested dicts; conflict with a non-dict raises `ValueError("Cannot set a.b in a due to existing value: 1")`).
  * unknown (`if unknown != EXCLUDE`): `for key in set(data) - {load data keys}` — **set iteration
    order (hash-seed dependent, see §16)**; INCLUDE → `ret[key] = data[key]` (raw, dotted keys not
    unpacked — `test_unknown_fields_do_not_unpack_dotted_names`); RAISE → store `["Unknown field."]`
    under `key` (at `index`). `dump_only` fields are unknown on load (`test_dump_only_fields_considered_unknown`).
* **`Field.deserialize(value, attr=None, data=None, **kwargs)`** (`fields.py:350`):
  `_validate_missing(value)` (missing+required → `required`; `None` and not allow_none → `null`);
  missing → `load_default()` if callable else `load_default`; apply `pre_load` callables in order;
  `if allow_none and value is None: return None` (checked **after** pre_load);
  `output = _deserialize(value, attr, data, **kwargs)`; `_validate(output)` =
  `And(*self.validators)(output)`; apply `post_load` callables; return.
  Validators' **return values are ignored** (a validator returning `False` does not fail;
  `validator_failed` is a dead message key).
* **`_invoke_field_validators`** (`:1124`): for each `@validates` hook and each field name:
  not in `self.fields` but in `declared_fields` (excluded by only/exclude) → skip
  (`test_ignored_if_not_in_only`); unknown → `ValueError('"x" field does not exist.')` raised at
  **load time**. Calls `validator(value, data_key=data_key)` with `value = item[attribute or name]`
  (absent → skipped; field_not_present). Errors stored under data_key (with index if many and
  index_errors). When the validator raises without valid_data, `item.pop(field_name)` removes the
  value — note it pops the **field name, not the attribute**, so with `attribute=` the invalid value
  stays in `valid_data` (probe: `{'b': 1}`). Runs even when field errors exist.
* **`_invoke_schema_validators`** (`:1174`): skip when `hook_many != pass_collection`; skip when
  `field_errors and skip_on_field_errors` (default True); many & not pass_collection →
  `zip(result, original_data, strict=True)` per item with `index=idx` (raises `ValueError` if
  lengths differ, e.g. `many=True` on a dict with `skip_on_field_errors=False` — probe);
  `_run_validator` (`:773`) calls `validator(output[, original], partial=, many=, unknown=)` and maps
  `err.field_name`: `_schema` stays; a name in `self.fields` or `declared_fields` → its data_key;
  anything else used verbatim (`test_allow_arbitrary_field_names_in_error`,
  `test_data_key_is_used_in_errors_dict`). Errors from multiple validators merge
  (`test_multiple_validators_merge_dict_errors`).

### 7.5 validate (`schema.py:815`)

`validate(data, *, many=None, partial=None)` → `_do_load(..., postprocess=False)` (unknown from the
instance); returns `exc.messages` on `ValidationError`, else `{}`. `handle_error` is still invoked
(`test_validate_with_custom_error_handler`); post_load never runs.

### 7.6 Hook invocation (`_invoke_processors`, `schema.py:1221`)

For each `(attr_name, hook_many, kwargs)` of the tag in resolve order: skip if
`hook_many != pass_collection`; `processor = getattr(self, attr_name)`; many & not pass_collection →
list comprehension over items (`pass_original` → `zip_longest(data, original_data)` — items added by a
collection processor receive `original=None`, `test_post_load_method_that_appends_to_data`); otherwise
called on the whole data. Keyword args: `many=` always; load processors and schema validators also
get `partial=` and `unknown=` (`test_load_processors_receive_unknown`). Return value replaces data
(returning `None` yields `None` — `test_decorated_processor_returning_none`). `ValidationError` from
pre_load/post_load becomes the whole error dict via `normalized_messages()`
(`test_decorator_error_handling_with_load*`); from pre/post_dump it propagates raw.

### 7.7 Nested schema resolution (`Nested`, `fields.py:468-655`)

`Nested(nested, *, only=None, exclude=(), many=None, unknown=None, **field_kwargs)`; `only`/`exclude`
must be **sequences** (`is_sequence_but_not_string`: sets are rejected here although `Schema()`
accepts them) → `StringNotCollectionError('"only" should be a collection of strings.')`.

`Nested.schema` (cached in `_schema`, resolved lazily on first use; `fields.py:555`):
1. `nested` callable and not a Schema class → call it (lambda / function, `TestSelfReference`).
2. dict → `Schema.from_dict(nested)` (`test_nested_instantiation_from_dict`).
3. Schema **instance** → `copy.copy(instance)` (shallow; not deepcopy — context objects need not be
   deep-copyable, `test_nested_field_with_unpicklable_object_in_context`); if `self.only` not None:
   `schema.only = set_class(self.only) & set_class(schema.only or schema.fields.keys())`
   (result ordered like the **schema's** existing fields — probe: Nested(O(), only=("c","a")) → a, c);
   exclude truthy → `set_class(self.exclude) | set_class(schema.exclude)`; `many` not None → override;
   then `schema._init_fields()` (re-binds the shared field objects).
4. Schema **class** → used; `str`/`bytes` → `class_registry.get_class(name, all=False)` (RegistryError
   if unknown or ambiguous); anything else → `ValueError("`Nested` fields must be passed a `Schema`, not <class ...>.")`.
   Instantiated as `schema_class(many=bool(self.many), only=self.only, exclude=self.exclude,
   load_only=self._nested_normalized_option("load_only"), dump_only=...("dump_only"))` where the
   normalised option takes `root.<option>` entries starting with `f"{self.name}."` and strips the prefix
   (`TestDeeplyNestedLoadOnly`, `test_list_nested_only_exclude_dump_only_load_only_propagated_to_nested`).
* `_serialize`: resolve schema first (so registry errors surface even for `None`), `None` → `None`,
  else `schema.dump(value, many=schema.many or self.many)` (nested hooks run).
* `_deserialize(value, attr, data, partial=None)`: `_test_collection` — if `schema.many or self.many`
  and value is not a collection → `make_error("type", input=, type=)` → `"Invalid type."`; then
  `_load`: `schema.load(value, unknown=self.unknown, partial=partial)`; a nested `ValidationError` is
  re-raised as `ValidationError(error.messages, valid_data=error.valid_data)` (data and field_name
  dropped). `unknown=None` means the nested schema's own setting (`test_nested_unknown_override`).
* **Pluck** (`:658`): `Pluck(nested, field_name, *, many=False, unknown=None, **kw)` = Nested with
  `only=(field_name,)`. `_field_data_key` = plucked field's data_key or name. Dump: `None` → `None`;
  many → `utils.pluck(list, key)`; else `ret[key]`. Load: wraps scalar(s) as `{key: v}` then `_load`.
  `TestPluckSchema`, `test_pluck_empty_data_key`.

## 8. Field catalogue (`fields.py`)

Common `Field.__init__` kwargs (`:180`): `load_default=missing, dump_default=missing, data_key=None,
attribute=None, validate=None, pre_load=None, post_load=None, required=False, allow_none=None,
load_only=False, dump_only=False, error_messages=None, metadata=None` (all keyword-only).
* `validators`/`pre_load`/`post_load` = `_normalize_processors`: None→`[]`, callable→`[f]`,
  non-string iterable→`list(it)` (elements not checked), else
  `ValueError("The 'validate' parameter must be a callable or an iterable of callables.")` (param name interpolated).
  The raw `validate` argument is also kept as `self.validate`.
* `allow_none = (load_default is None) if allow_none is None else allow_none`.
* `required=True` with `load_default` set → `ValueError("'load_default' must not be set for required fields.")`.
* `metadata = metadata or {}`; error messages merged over reversed MRO of `default_error_messages`
  then `error_messages` arg; `parent/name/root = None`.
* `make_error(key, **kwargs)` (`:276`): missing key → `AssertionError("ValidationError raised by `Cls`, but error key `k` does not exist in the `error_messages` dictionary.")`;
  `str`/`bytes` messages get `.format(**kwargs)` — a **bytes** message raises `AttributeError`
  (bytes has no `.format`; probe); dict/list messages returned verbatim.
* `__repr__` (`:233`): `<fields.Integer(dump_default=<marshmallow.missing>, attribute=None, validate=None, required=False, load_only=False, dump_only=False, load_default=<marshmallow.missing>, allow_none=False, error_messages={...})>`.
* Base `default_error_messages`: `required: "Missing data for required field."`,
  `null: "Field may not be null."`, `validator_failed: "Invalid value."` (never raised by the library).

| Field | Serialize (`_serialize`) | Deserialize (`_deserialize`) | Error keys → default messages |
|---|---|---|---|
| `Raw` | identity | identity | — |
| `Nested`, `Pluck` | §7.7 | §7.7 | `type: "Invalid type."` |
| `List(cls_or_instance)` | `None`→None; `[inner._serialize(each, attr, obj) ...]` over any iterable (strings iterate chars) | not `is_collection` → `invalid`; each item via `inner.deserialize(each, **kwargs)`; failures collected as `{idx: messages}`, `valid_data` appended when not None; raise `ValidationError(errors, valid_data=result)` | `invalid: "Not a valid list."`; inner must be Field class/instance else `ValueError("The list elements must be a subclass or instance of marshmallow.fields.Field.")` |
| `Tuple(tuple_fields)` | `None`→None; `tuple(f._serialize(v) for f,v in zip(..., strict=True))` (length mismatch → raw `ValueError`) | not sequence-but-not-string → `invalid`; `Length(equal=n)` → `"Length must be {n}."`; per-element errors `{idx: msgs}` | `invalid: "Not a valid tuple."`; ctor errors `"tuple_fields must be an iterable of Field classes or instances."`, `'Elements of "tuple_fields" must be subclasses or instances of marshmallow.fields.Field.'` |
| `String` | `None`→None; `ensure_text_type` (bytes decoded utf-8, else `str()`) | not str/bytes → `invalid`; bytes decode failure → `invalid_utf8` | `invalid: "Not a valid string."`, `invalid_utf8: "Not a valid utf-8 string."` |
| `UUID` | `None`→None; `str(value)` | UUID passthrough; 16-byte `bytes` → `UUID(bytes=)`; else `UUID(value)`; ValueError/AttributeError/TypeError → `invalid_uuid` | `invalid_uuid: "Not a valid UUID."` |
| `Number` (abstract; `num_type` abstract property; cannot be instantiated) | `None`→None; `_format_num(value)` (errors propagate raw); `as_string` → `_to_string` | `True/False` → `invalid`; `_format_num`; TypeError/ValueError → `invalid`; OverflowError → `too_large` | `invalid: "Not a valid number."`, `too_large: "Number too large."` |
| `Integer(strict=False, as_string=False)` | `int(value)` (truncates floats) | strict: not `numbers.Integral` → `invalid`; non-strict `int(1.5) == 1` (truncation, probe), `int("1.5")` → invalid, `inf` → `too_large` | `invalid: "Not a valid integer."` |
| `Float(allow_nan=False, as_string=False)` | `float(value)`; `str()` when as_string | `float(value)`; nan/±inf (also from strings `"nan"`, `"inf"`) → `special` unless allow_nan; `10**400` → too_large | `special: "Special numeric values (nan or infinity) are not permitted."` |
| `Decimal(places=None, rounding=None, *, allow_nan=False, as_string=False)` | `Decimal(str(value))`, NaN normalised to `Decimal("NaN")` when allow_nan, quantize to `Decimal((0,(1,),-places))` with `rounding` if finite; as_string → `format(v, "f")` (fixed point) | same conversion; `decimal.InvalidOperation` → `invalid` (no input kw); nan/inf → `special` unless allow_nan; floats go through `str()` | inherits `invalid`/`too_large`; `special` as Float |
| `Boolean(truthy=None, falsy=None)` | identity (no conversion) | empty `truthy` → `bool(value)`; `value in truthy` → True; `in falsy` → False; unhashable (`TypeError`) or neither → `invalid` | `invalid: "Not a valid boolean."`; default truthy `{"t","T","true","True","TRUE","on","On","ON","y","Y","yes","Yes","YES","1",1}`, falsy `{"f","F","false","False","FALSE","off","Off","OFF","n","N","no","No","NO","0",0}` (`True==1`, `1.0==1`, `0.0==0` match by hash/eq) |
| `_TemporalField(format=None)` (abstract) | `None`→None; `SERIALIZATION_FUNCS[format]` else `value.strftime(format)` | instance of `getattr(dt, OBJ_TYPE)` passthrough (so `Date` accepts a `datetime` unchanged, probe); `DESERIALIZATION_FUNCS[format]` else `_make_object_from_format` (strptime); TypeError/AttributeError/ValueError/OverflowError → `invalid` | `invalid: "Not a valid {obj_type}."`, `invalid_awareness: "Not a valid {awareness} {obj_type}."`, `format: '"{input}" cannot be formatted as a {obj_type}.'` (dead key) |
| `DateTime` | `iso`/`iso8601` → `datetime.isoformat`; `rfc`/`rfc822` → `email.utils.format_datetime`; `timestamp`/`timestamp_ms` → `utils.timestamp(_ms)` (float; naive treated as UTC) | `iso` → `datetime.fromisoformat`; `rfc` → `email.utils.parsedate_to_datetime`; `timestamp(_ms)` → `utils.from_timestamp(_ms)` (naive UTC result; bool/negative rejected); else `datetime.strptime` | obj_type `datetime`; Meta option `datetimeformat` |
| `NaiveDateTime(format=None, *, timezone=None)` | as DateTime | aware result: timezone None → `invalid_awareness` (`awareness="naive"`), else `astimezone(tz).replace(tzinfo=None)` | |
| `AwareDateTime(format=None, *, default_timezone=None)` | as DateTime | naive result: default None → `invalid_awareness` (`"aware"`), else `replace(tzinfo=default)` | |
| `Time` | `iso` → `time.isoformat`, else strftime | `time.fromisoformat`, else `strptime(...).time()` | obj_type `time`; Meta `timeformat` |
| `Date` | `iso` → `date.isoformat` (a datetime dumps as date part via `date.isoformat`), else strftime | `date.fromisoformat`, else `strptime(...).date()` | overrides `invalid: "Not a valid date."`; Meta `dateformat` |
| `TimeDelta(precision="seconds")` | `None`→None; `timedelta_to_microseconds(v) / unit_us` (single division, float) | timedelta passthrough; bool → `invalid`; `float(value)` TypeError/ValueError → `invalid`, Overflow → `too_large`; `timedelta(**{precision: value})` Overflow/ValueError (inf/nan) → `invalid` | `invalid: "Not a valid period of time."`, `too_large`, `format: "{input!r} cannot be formatted as a timedelta."` (dead); precision lower-cased, must be weeks/days/hours/minutes/seconds/milliseconds/microseconds else `ValueError("The precision must be one of: weeks, days, hours, minutes, seconds, milliseconds, microseconds.")` |
| `Mapping(keys=None, values=None)` (abstract `mapping_type`) / `Dict` (`mapping_type = dict`) | `None`→None; no key/value field → `mapping_type(value)`; keys via `key_field._serialize(k, None, None)`; values via `value_field._serialize(v, None, None)` | not `Mapping` → `invalid`; keys via `key_field.deserialize` (errors → `errors[key]["key"]`), values via `value_field.deserialize` (errors → `errors[key]["value"]`, valid_data kept if key valid); result only contains keys that deserialised | `invalid: "Not a valid mapping type."`; ctor errors for keys/values not Field |
| `Url(*, relative=False, absolute=True, schemes=None, require_tld=True)` (String) | as String | as String + `validate.URL(...)` inserted at **position 0** of validators | `invalid: "Not a valid URL."` (must be str else `ValueError('"invalid" error message must be a string.')`) |
| `Email` (String) | as String | as String + `validate.Email` at position 0 | `invalid: "Not a valid email address."` |
| `IP(*, exploded=False)` / `IPv4` / `IPv6` | `None`→None; `.exploded` or `.compressed` | `(DESERIALIZATION_CLASS or ipaddress.ip_address)(ensure_text_type(value))`; ValueError/TypeError → `invalid_ip` | `"Not a valid IP address."` / `"...IPv4 address."` / `"...IPv6 address."` |
| `IPInterface` / `IPv4Interface` / `IPv6Interface` | same | `ip_interface` / class; → `invalid_ip_interface` | `"Not a valid IP interface."` / `IPv4` / `IPv6` variants |
| `Enum(enum, *, by_value=False)` | `None`→None; name (by symbol) or `.value`, then `self.field._serialize` | member instance passthrough; `self.field._deserialize(value)` (String / Raw / given field — its errors propagate, e.g. "Not a valid string."); by value → `enum(val)` ValueError → `unknown`; by name → `enum[val]` KeyError → `unknown` | `unknown: "Must be one of: {choices}."` — `choices_text` precomputed from names or serialized values; by_value with a `None` member and no explicit allow_none → allow_none True |
| `Method(serialize=None, deserialize=None)` | `_CHECK_ATTRIBUTE=False`; bound schema method `(obj)` or `missing` if no serialize | bound method `(value)` or identity | dump_only = serialize and not deserialize; load_only = deserialize and not serialize (overrides user kwargs) |
| `Function(serialize=None, deserialize=None)` | `serialize_func(obj)` | `deserialize_func(value)` or identity | same dump_only/load_only rule; non-callable → `TypeError` at construction |
| `Constant(constant)` | always `constant` (not called even if callable) | always `constant`; missing input → `load_default` = constant (**called if callable**, probe) ⇒ always present in output; `_validate_missing` only checks `null` | constant `None` with allow_none unset → allow_none True |

Aliases: `Str = String`, `Bool = Boolean`, `Int = Integer`, `URL = Url` (`fields.py:2145-2149`).

## 9. Validator catalogue (`validate.py`)

All raise `ValidationError(message)`; messages are `str.format`-interpolated. `Validator.__repr__` =
`<Cls({_repr_args()}, error={error!r})>`. **Several validators format the error message before
checking** (`URL`, `Email`), so a custom message with an unknown placeholder raises `KeyError` even
for valid input (probe).

| Validator | Semantics | Default message(s) / placeholders |
|---|---|---|
| `And(*validators)` | calls all; list messages extended, dict messages appended; merges `err.kwargs`; raises `ValidationError(errors, **kwargs)`; returns value | — |
| `URL(*, relative=False, absolute=True, schemes=None, require_tld=True, error=None)` | both False → `ValueError("URL validation cannot set both relative and absolute to False.")`; empty → fail; if `"://"` in value the lower-cased scheme must be in `schemes` (default `{"http","https","ftp","ftps"}`, given schemes lower-cased); regex memoised per (relative, absolute, require_tld), `re.IGNORECASE`, unicode letters `\u00a1-\uffff`, localhost/IPv4/IPv6 hosts, optional dotless host when not require_tld; `file:///` rewritten to `file://localhost/` before matching | `"Not a valid URL."`, `{input}` |
| `Email(*, error=None)` | requires `@`; `rsplit("@",1)`; user regex (dot-atom or quoted string), domain regex or `localhost` whitelist or `[IPv4]` literal | `"Not a valid email address."`, `{input}` |
| `Range(min=None, max=None, *, min_inclusive=True, max_inclusive=True, error=None)` | min checked first; message_all when both bounds | `"Must be greater than or equal to {min}."` / `"greater than"`; `"Must be less than or equal to {max}."` / `"less than"`; `"Must be {min_op} {min} and {max_op} {max}."`; `{input},{min},{max}` |
| `Length(min=None, max=None, *, equal=None, error=None)` | `equal` with min/max → `ValueError("The `equal` parameter was provided, maximum or minimum parameter must not be provided.")`; uses `len()` | `"Shorter than minimum length {min}."`, `"Longer than maximum length {max}."`, `"Length must be between {min} and {max}."`, `"Length must be {equal}."` |
| `Equal(comparable, *, error=None)` | `value != comparable` | `"Must be equal to {other}."`, `{input},{other}` |
| `Regexp(regex, flags=0, *, error=None)` | str/bytes compiled with flags, else used as is; `regex.match` (anchored at start only) | `"String does not match expected pattern."`, `{input},{regex}` (pattern) |
| `Predicate(method, *, error=None, **kwargs)` | `getattr(value, method)(**kwargs)` falsy → fail (AttributeError propagates) | `"Invalid input."`, `{input},{method}` |
| `NoneOf(iterable, *, error=None)` | `value in iterable` → fail; `TypeError` swallowed (passes); `values_text` computed at init | `"Invalid input."`, `{input},{values}` |
| `OneOf(choices, labels=None, *, error=None)` | `value not in choices` or `TypeError` → fail; `choices_text`/`labels_text` computed at init (a generator `choices` is consumed by init ⇒ later membership checks see an exhausted iterator — probe); `options(valuegetter=str)` yields `(valuegetter(choice), label)` pairs with labels padded with `""`/truncated | `"Must be one of: {choices}."`, `{input},{choices},{labels}` |
| `ContainsOnly(choices, labels=None, *, error=None)` | every element must be in choices (no set ops; unhashables OK; empty valid); error `{input}` is `", ".join(str(v))` of the value | `"One or more of the choices you made was not in: {choices}."` |
| `ContainsNoneOf(iterable, *, error=None)` | any element in iterable → fail | `"One or more of the choices you made was in: {values}."` |

## 10. ErrorStore / merge_errors (`error_store.py`)

* `ErrorStore().errors = {}`; `store_error(messages, field_name="_schema", index=None)`:
  `messages = copy_containers(messages)` (deep copy of list/dict containers only); wrap as
  `{field_name: messages}` unless (`field_name == "_schema"` and messages is a dict); wrap as
  `{index: ...}` when index is not None; `self.errors = merge_errors(self.errors, messages)`.
* `merge_errors(e1, e2)` (`:37`): falsy e1 → e2; falsy e2 → e1; list+list → `e1.extend(e2)` (**mutates
  e1**); list+dict → `e2["_schema"] = merge(e1, e2.get("_schema"))`; list+other → append; dict+dict →
  recursive per key (mutates e1); dict+other → `e1["_schema"] = merge(e1.get("_schema"), e2)`;
  scalar+list → `[e1, *e2]`; scalar+dict → into `_schema`; scalar+scalar → `[e1, e2]`.
  `TestMergeErrors` (31 cases incl. `test_list_not_changed`, `test_dict_not_changed` — inputs passed
  through `store_error` are protected by `copy_containers`).
* Error dict key order = insertion order (load fields in declaration order, then unknown keys,
  then field validators, then schema validators); indices are `int` keys.

## 11. Exceptions (`exceptions.py`)

* `SCHEMA = "_schema"`. `MarshmallowError(Exception)`.
* `ValidationError(message, field_name="_schema", data=None, valid_data=None, **kwargs)`:
  `messages = [message]` for `str`/`bytes`, else the object as is (list/dict); stores `field_name`,
  `data`, `valid_data`, `kwargs`; `str(err)` = `str(message)` (Exception args = `(message,)`).
  `normalized_messages()` → `messages` if field is `_schema` and messages is a dict, else
  `{field_name: messages}`. `messages_dict` property → dict or
  `TypeError("cannot access 'messages_dict' when 'messages' is of type list")`.
* `RegistryError(NameError)`, `StringNotCollectionError(MarshmallowError, TypeError)`,
  `_FieldInstanceResolutionError(MarshmallowError, TypeError)` (internal, converted to `ValueError`
  by List/Tuple/Mapping/Enum constructors).

## 12. Class registry (`class_registry.py`)

`register(classname, cls)`: fullpath `f"{cls.__module__}.{classname}"`; simple-name entry appended
only if no registered class with that name comes from the **same module** (re-definition in the same
module keeps the first object under the short name), created if absent; fullpath entry is
**replaced** with `[cls]` when present (`test_serializer_class_registry_override_if_same_classname_same_module`).
`get_class(classname, *, all=False)`: unknown → `RegistryError("Class with name 'X' was not found. You may need to import the class.")`;
several and not `all` → `RegistryError("Multiple classes with name 'X' were found. Please use the full, module-qualified path.")`;
`all=True` returns the list only when there are several (single → the class).
Registration happens for every Schema subclass with `Meta.register` true (`test_register_class_meta_option`).

## 13. Decorators (`decorators.py`)

Tags: `pre_dump`, `post_dump`, `pre_load`, `post_load`, `validates`, `validates_schema`.
`set_hook(fn, tag, *, many=False, **kwargs)`: `fn is None` → returns `functools.partial(set_hook, tag=, many=, **kwargs)`
(decorator factory); else ensures `fn.__marshmallow_hook__` (a `defaultdict(list)`), appends
`(many, kwargs)` under the tag (skipped if the attribute exists but is `None`, cf.
`MarshmallowHook.__marshmallow_hook__ = None`) and returns `fn` unchanged.
`validates(*field_names)` → kwargs `{field_names}`; `validates_schema(fn=None, *, pass_collection=False,
pass_original=False, skip_on_field_errors=True)`; `pre_dump(fn=None, *, pass_collection=False)`;
`post_dump(..., pass_collection=False, pass_original=False)`; `pre_load(..., pass_collection=False)`;
`post_load(..., pass_collection=False, pass_original=False)`. Only instance methods are supported.

## 14. utils (`utils.py`)

`is_generator` (generator function or generator object); `is_iterable_but_not_string`
(`__iter__` and no `strip` attribute, or generator); `is_sequence_but_not_string`
(`collections.abc.Sequence`, not str/bytes); `is_collection` (iterable-not-string and not Mapping);
`is_aware(dt)`; `from_timestamp(v)` (bool → `ValueError("Not a valid POSIX timestamp")`, `float(v)`,
negative → same, `fromtimestamp(v, tz=UTC).replace(tzinfo=None)`, Overflow → `"Timestamp is too large"`,
OSError → `"Error converting value to datetime"`); `from_timestamp_ms` (bool check, `/1000`);
`timestamp(dt)` (naive treated as UTC → `.timestamp()`), `timestamp_ms` (`*1000`);
`ensure_text_type` (bytes→utf-8 decode, else `str()`); `pluck(dictlist, key)`;
`get_value(obj, key, default=missing)` — dotted keys walk each part; `_get_value_for_key`: objects
without `__getitem__` → `getattr(obj, key, default)`; else `obj[key]`, on
KeyError/IndexError/TypeError/AttributeError → `getattr(obj, key, default)` (so `get_value([1,2], "0")`
→ missing; objects whose `__getitem__` does not raise never fall back to attributes);
`set_value(dct, key, value)` (dotted → `setdefault(head, {})`, non-dict → ValueError);
`callable_or_raise`; `timedelta_to_microseconds`.

## 15. Experimental Context (`experimental/context.py`)

Module-level `ContextVar("context")`. `Context(context)`: `__enter__` sets the var (token stored) and
returns self; `__exit__` resets with the token (nesting restores the outer value); `Context.get(default=...)`
(classmethod) → current value, `default` if given and unset, else `LookupError`. `Context[T]` is a
typing generic alias (`UserSchemaContext = Context[UserContext]`, same ContextVar). Used from
Function/Method fields, hooks and validators (`test_context.py`, 12 tests). Being contextvars-based it is
thread- and asyncio-task-local.

## 16. Implementation-defined / non-deterministic behaviour (must be documented, not "fixed")

1. **Unknown-field order** (`schema.py:695`): iterates `set(data) - fields`; the order of RAISE error keys
   and of INCLUDE keys in the result depends on `PYTHONHASHSEED` (probe with seeds 0–3 gives four
   different orders). Differential tests must compare these as sets / fixed seeds.
2. **Hook order** = alphabetical by method name (`dir()`), not definition order; the docs say the
   order is "not guaranteed".
3. `Boolean.truthy/falsy`, `URL.default_schemes`, `OneOf` over a set: `choices_text` order follows set
   iteration (hash-seed dependent for strings).
4. Error message `Invalid fields for ...: OrderedSet([...])` embeds a repr.
5. Floating-point output of `TimeDelta`, `timestamp` and `Float.as_string` uses CPython `float` repr.

## 17. Extension points (all must survive the port)

* **Schema subclassing & metaclass**: declared fields, `Meta` (+ inheritance rules §6), `include`,
  `class Meta(Schema.Meta)` typing helper.
* **Overridable Schema methods**: `get_attribute(obj, attr, default)`, `handle_error(error, data, *, many, **kwargs)`,
  `on_bind_field(field_name, field_obj)`, and the private orchestration methods users do override
  in practice (`_serialize`, `_deserialize`, `_do_load`, `_invoke_*`, `_run_validator`,
  `_call_and_store`, `_init_fields`, `_bind_field`).
* **Schema class attributes**: `TYPE_MAPPING` (unused internally — consumed by third-party
  libraries; must exist with identical contents), `error_messages`, `_default_error_messages`,
  `OPTIONS_CLASS` (custom `SchemaOpts` subclasses reading extra Meta options —
  `docs/extending/custom_options.rst`), `set_class` (OrderedSet; affects only/exclude containers and
  ordering), `dict_class` (output mapping type for dump/load — `test_set_dict_class`),
  `SchemaMeta.get_declared_fields` (classmethod hook for plugins), `resolve_hooks`.
* **Hooks**: the six decorators, `pass_collection`, `pass_original`, `skip_on_field_errors`; hooks
  receive `many`, `partial`, `unknown`.
* **Custom fields**: subclass `Field` overriding `_serialize`, `_deserialize`, `_validate`,
  `_validate_missing`, `get_value`, `serialize`, `deserialize`, `_bind_to_schema`, `make_error`;
  class attrs `default_error_messages`, `_CHECK_ATTRIBUTE`; Number subclasses (`num_type`,
  `_format_num`, `_validated`, `_to_string`); Mapping subclasses (`mapping_type`); temporal
  subclasses (`SERIALIZATION_FUNCS`, `DESERIALIZATION_FUNCS`, `DEFAULT_FORMAT`, `OBJ_TYPE`,
  `SCHEMA_OPTS_VAR_NAME`, `_make_object_from_format`); IP subclasses (`DESERIALIZATION_CLASS`);
  `Boolean.truthy/falsy`; `TimeDelta` unit constants. Field-level `validate`, `pre_load`,
  `post_load`, `metadata`, `error_messages`.
* **Custom validators**: any callable raising `ValidationError`; subclasses of `validate.Validator`
  (`_repr_args`, `error`), `OneOf.options`.
* **render_module**: any object with `dumps`/`loads` (`json`, `simplejson` in tests — `test_render_module`).
* **Accessors**: `Field.get_value(..., accessor=)`, `utils.get_value`.
* **Registry**: string names in `Nested` (short or module-qualified).
* **Context**: `marshmallow.experimental.context.Context`.

## 18. Edge-case catalogue evidenced by tests (selection; all 1198 node ids are in `tests_collected.txt`)

| Behaviour | Test(s) |
|---|---|
| Field classes (not instances) rejected at class creation | `test_schema.py::test_fields_must_be_declared_as_instances` |
| Declared order preserved on dump/load; nested only-order preserved | `test_options.py::TestFieldOrdering::*` |
| `only=()` dumps nothing; `only` limited to `Meta.fields`; invalid only/exclude → ValueError; strings rejected | `test_only_empty`, `test_only_bounded_by_fields`, `test_invalid_only_param`, `test_only_and_exclude_as_string`, `test_invalid_only_and_exclude_with_fields` |
| Dotted only/exclude through Nested, List, Dict, deep nesting, inheritance & intersection rules | `test_nested_only*`, `test_nested_exclude*`, `test_deeply_nested_only_and_exclude`, `TestListNested`, `TestDictNested`, `test_nested_with_sets`, `test_nested_custom_set_in_exclude_reusing_schema` |
| Nested `many` override rules | `test_nested_many_should_override_schema_many_case1/2`, `test_nested_instance_many` |
| load_only/dump_only propagate by dotted names via root | `TestDeeplyNestedLoadOnly`, `TestDeeplyNestedListLoadOnly`, `test_*_nested_only_exclude_dump_only_load_only_propagated_to_nested` |
| data_key `""`, data_key in errors, attribute symmetry, attribute errors use data key | `test_deserialize_with_data_key_as_empty_string`, `test_serialize_with_data_key_as_empty_string`, `test_deserialize_with_attribute_param_error_returns_data_key_not_attribute_name` |
| Collisions | `test_data_key_collision`, `test_attribute_collision` |
| `allow_none` implied by `load_default=None`; None handling for all fields | `TestDeserializingNone::*`, `test_all_fields_serialize_none_to_none` |
| `required` + `load_default` forbidden; required message customisable | `test_error_raised_if_missing_is_set_on_required_field`, `test_required_message_can_be_changed` |
| Validators only run when value provided; multiple validators accumulate; generator of validators | `test_required_value_only_passed_to_validators_if_provided`, `test_multiple_errors_can_be_stored_for_a_field`, `TestValidation::test_*_with_validators` |
| Url/Email insert their validator first so errors accumulate | `test_multiple_errors_can_be_stored_for_an_email_field`, `..._url_field` |
| Field pre_load/post_load (order, None, errors, bad types) | `test_fields.py::TestFieldPreAndPostLoad::*` |
| Number: bool rejected, strict ints, overflow, as_string, Decimal places/rounding/special values, fixed point string | `test_integer_field_deserialization`, `test_strict_integer_field_deserialization`, `test_float_field_overflow`, `test_decimal_field_*`, `test_decimal_field_fixed_point_representation` |
| Boolean custom/empty truthy | `test_boolean_field_deserialization_with_*` |
| DateTime formats, rfc/iso/timestamp(_ms), bool timestamps rejected, overflow, naive/aware | `test_rfc_datetime_field_deserialization`, `test_timestamp_field_deserialization`, `test_boolean_timestamp_field_deserialization`, `test_overflow_*`, `test_naive_datetime_with_timezone`, `test_aware_datetime_default_timezone` |
| Meta dateformat/datetimeformat/timeformat; List inner inherits format | `test_datetimeformat_option`, `test_dateformat_option`, `test_timeformat_option`, `test_datetime_list_inner_format` |
| TimeDelta precision/rounding/overflow | `test_timedelta_field*`, `test_invalid_timedelta_precision`, `test_overflow_timedelta_field_deserialization` |
| Dict key/value structure and error shapes | `test_structured_dict_*` |
| Enum by symbol/value/field, `None` member | `test_enum_field_*`, `test_enum_by_value_allow_none_default` |
| Method/Function dump_only/load_only inference; uncallables rejected; AttributeError not swallowed | `test_method_field_*`, `test_function_field_*` |
| Constant always present | `test_constant_is_always_included_in_*` |
| List over generators, sets, custom iterables | `test_list_field_work_with_*` |
| unknown precedence (load arg > instance > Meta), with data_key, with index_errors=False, nested override | `test_unknown_fields_deserialization*`, `test_nested_unknown_override`, `test_nested_unknown_validation` |
| partial (bool, collection, dotted, tuple, default, data_key) | `test_partial_*`, `test_nested_partial_*`, `test_deeply_nested_partial_load` |
| many: indices, empty, invalid type, nested many invalid type | `test_load_many_stores_error_indices`, `test_load_many_invalid_input_type`, `test_load_many_in_nested_*`, `test_validate_many_doesnt_store_index_if_index_errors_option_is_false` |
| valid_data on failure (incl. nested) | `test_load_validation_error_stores_input_data_and_valid_data`, `test_nested_data_is_stored_when_validation_fails` |
| Hooks: pass_original single/many, inheritance, error handling, nested+pass_collection, receive unknown, appending items | `test_decorators.py::*` (32 tests) |
| `@validates` with attribute/data_key/multiple fields/precedence/missing field | `TestValidatesDecorator::*` |
| `@validates_schema` skip_on_field_errors, arbitrary field names, nested many | `TestValidatesSchemaDecorator::*` |
| handle_error override for load/validate/validators | `test_schema.py::MySchema::test_*custom_error_handler*` |
| Registry semantics | `test_registry.py::*` |
| merge_errors matrix | `test_error_store.py::TestMergeErrors::*` |
| ValidationError API | `test_exceptions.py::TestValidationError::*` |
| Validators incl. IDN URLs/emails, file URLs, custom schemes, repr strings, unhashable members | `test_validate.py::*` (65 tests) |
| Context nesting & propagation to nested/list/dict fields, unpicklable values | `test_context.py::TestContext::*` |
| utils: missing singleton copy, get_value on namedtuple/objects, set_value, timestamps | `test_utils.py::*` |
| Named tuples / slices / generators as dump input | `test_serializing_named_tuple*`, `test_serializing_slice`, `test_nested_field_many_serializing_generator` |
| `dict_class` override, `from_dict`, `on_bind_field` (incl. nested) | `test_set_dict_class`, `TestFromDict::*`, `test_on_bind_field_hook`, `test_nested_on_bind_field_hook` |

Additional subtle behaviours **not covered by the tests** but verified by probes during this audit
(probe scripts reproduced in the matrix notes): Integer truncation of floats; `Date` accepting
`datetime`; bytes error messages raising `AttributeError`; `Constant` calling a callable constant on
load only; validators returning `False` are ignored; `@validates` + `attribute` leaves the invalid
value in `valid_data`; invalid `unknown` values behave like EXCLUDE; undeclared dotted parent in
`only` raises `KeyError`; Tuple ignores dotted only/exclude; Nested instance+only orders by schema
fields; schema-validator `zip(strict=True)` `ValueError`; `OneOf(generator)` exhaustion; eager
message formatting in URL/Email.

## 19. Documentation-only, packaging and typing items (explicit justification)

| Item | Runtime behaviour? | Port treatment |
|---|---|---|
| `src/marshmallow/py.typed` | No (PEP 561 marker) | ship the same marker in `python/marshmallow/py.typed` |
| `types.py` aliases & Protocols (`SchemaValidator`, `RenderModule`) | No (imported only for annotations; Protocols are never instantiated/checked at runtime) | keep the module verbatim in the Python shell so `from marshmallow.types import ...` keeps working; nothing to implement natively |
| `typing.overload` stubs (`Field.deserialize`, `Regexp.__call__`, `class_registry.get_class`) | No | keep for type checkers |
| TypeVars, `Generic[...]` parameters, `_BaseFieldKwargs` TypedDict (`Unpack` kwargs) | No (typing only; `Field[int]` subscription must keep working at runtime) | keep in the shell |
| `tests/mypy_test_cases/*` | No (type-checked by `mypy`, not collected by pytest) | keep; type-check against the port as an optional gate |
| `orderedset.py` `if __name__ == "__main__"` demo | Only when run as a script (prints set algebra) | keep verbatim (no library behaviour) |
| `docs/` (Sphinx, RTD), `README.rst`, `CHANGELOG.rst`, `AUTHORS.rst`, `RELEASING.md`, `SECURITY.md` | No | not ported; referenced for semantics only |
| `examples/*.py` | User-level scripts (flask example needs flask/sqlalchemy) | used as end-to-end smoke tests where dependencies allow |
| `performance/benchmark.py` | Benchmark harness | used as the Python-vs-port benchmark baseline |
| `pyproject.toml` (flit), `tox.ini`, `uv.lock`, pre-commit, ruff, mypy, renovate, `.github/*` | Build/CI/governance | replaced by the port's maturin/cargo build; no runtime behaviour |
| `Schema.Meta` annotation-only attributes (incl. documented `additional`) | No (documentation/typing; `SchemaOpts` reads the real values) | keep annotations; `additional` stays ignored |
| `validator_failed`, temporal/TimeDelta `format` error keys | Never raised by the library but part of `error_messages` dicts (visible in `repr` and overridable) | must still be present with identical text |
| `BaseSchema` alias | Yes (alias) | keep |

## 20. Mapping to the port (summary; per-item destinations in `FEATURE_PARITY_MATRIX.csv`)

Per `docs/ARCHITECTURE.md`: Python-level classes (Schema, SchemaMeta, SchemaOpts, Field
hierarchy, validators, decorators, exceptions, registry, OrderedSet, Context, types) remain in
`python/marshmallow` as an API shell; the hot paths (`dump`/`_serialize`, `load`/`_do_load`/
`_deserialize`, built-in field (de)serialisation, built-in validators, error store, hook dispatch)
execute in `crates/marshmallow-py` (`marshmallow._native`) with leaf algorithms in
`crates/marshmallow-core` (`temporal`, `number`, `uuid`, `ip`, `validate`, `errors`, `pyformat`);
user code (custom fields, validators, hooks, `get_attribute`/`handle_error` overrides, Method/Function
callables, `render_module`) is invoked as Python callbacks. `crates/marshmallow-rs` provides a
standalone pure-Rust engine with the same semantics. All statuses are `UNTESTED` until execution
evidence is attached.
