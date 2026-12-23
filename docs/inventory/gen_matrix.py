#!/usr/bin/env python
"""Build <root>/FEATURE_PARITY_MATRIX.csv from python_inventory.json + behaviour_features.py.

    "<root>/.venv-ref/bin/python" docs/inventory/gen_inventory.py   # first
    "<root>/.venv-ref/bin/python" docs/inventory/gen_matrix.py

One row per inventory item (id PY-xxxx, same id as python_inventory.csv) and one row per
behavioural feature (id FEAT-xxxx). Destinations follow docs/ARCHITECTURE.md. Every status is
UNTESTED: final statuses are assigned only after execution evidence exists.
"""

from __future__ import annotations

import csv
import importlib.util
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

DEST = {
    "schema_native": "crates/marshmallow-py (native engine: schema plan executor) + python/marshmallow/schema.py (API shell; delegates to _native); standalone: crates/marshmallow-rs::schema",
    "schema_shell": "python/marshmallow/schema.py (API shell; class construction stays Python); standalone: crates/marshmallow-rs::schema",
    "field_native": "crates/marshmallow-py (native engine: built-in field kinds) + python/marshmallow/fields.py (API shell); standalone: crates/marshmallow-rs::fields",
    "field_shell": "python/marshmallow/fields.py (API shell; read by the native plan compiler); standalone: crates/marshmallow-rs::fields",
    "temporal": "crates/marshmallow-core::temporal (fromisoformat/isoformat, RFC 822, strptime, timestamps) via crates/marshmallow-py; python/marshmallow/fields.py (API shell)",
    "number": "crates/marshmallow-core::number (int/float/Decimal conversion & repr) via crates/marshmallow-py; python/marshmallow/fields.py (API shell)",
    "uuid": "crates/marshmallow-core::uuid via crates/marshmallow-py; python/marshmallow/fields.py (API shell)",
    "ip": "crates/marshmallow-core::ip via crates/marshmallow-py; python/marshmallow/fields.py (API shell)",
    "validate_native": "crates/marshmallow-core::validate (URL/Email regex, Range/Length/... semantics) via crates/marshmallow-py; python/marshmallow/validate.py (API shell); standalone: crates/marshmallow-rs::validate",
    "validate_shell": "python/marshmallow/validate.py (API shell); standalone: crates/marshmallow-rs::validate",
    "errors": "crates/marshmallow-core::errors (merge_errors/copy_containers) via crates/marshmallow-py (native ErrorStore); python/marshmallow/error_store.py (API shell)",
    "pyformat": "crates/marshmallow-core::pyformat (str.format subset) via crates/marshmallow-py; Python fallback for non-trivial format specs",
    "exceptions": "python/marshmallow/exceptions.py (API shell; instances raised by _native)",
    "registry": "python/marshmallow/class_registry.py (API shell); standalone: crates/marshmallow-rs::registry",
    "decorators": "python/marshmallow/decorators.py (API shell); hook dispatch in crates/marshmallow-py",
    "utils_native": "crates/marshmallow-py (native accessor/predicates) + python/marshmallow/utils.py (API shell)",
    "utils_shell": "python/marshmallow/utils.py (API shell)",
    "constants": "python/marshmallow/constants.py (API shell; `missing` singleton shared with _native by identity)",
    "orderedset": "python/marshmallow/orderedset.py (API shell)",
    "context": "python/marshmallow/experimental/context.py (API shell; contextvars)",
    "types": "python/marshmallow/types.py / py.typed (typing only; no runtime behaviour)",
    "init": "python/marshmallow/__init__.py (API shell; identical re-exports)",
    "packaging": "pyproject.toml (maturin) + Cargo workspace",
    "docs": "n/a (documentation / examples / benchmark harness)",
}

NATIVE_SCHEMA = {
    "Schema._serialize", "Schema.dump", "Schema._deserialize", "Schema.load", "Schema.validate",
    "Schema._do_load", "Schema._call_and_store", "Schema._run_validator",
    "Schema._invoke_dump_processors", "Schema._invoke_load_processors",
    "Schema._invoke_field_validators", "Schema._invoke_schema_validators", "Schema._invoke_processors",
}
SCHEMA_CALLBACK = {"Schema.get_attribute", "Schema.handle_error", "Schema.on_bind_field"}
FIELD_HOT = {
    "serialize", "deserialize", "_serialize", "_deserialize", "_validate", "_validate_all",
    "_validate_missing", "get_value", "make_error", "_validated", "_format_num", "_to_string",
    "_test_collection", "_load", "_field_data_key",
}
TEMPORAL_CLASSES = {"_TemporalField", "DateTime", "NaiveDateTime", "AwareDateTime", "Time", "Date", "TimeDelta"}
NUMBER_CLASSES = {"Number", "Integer", "Float", "Decimal"}
IP_CLASSES = {"IP", "IPv4", "IPv6", "IPInterface", "IPv4Interface", "IPv6Interface"}
UTILS_NATIVE = {"get_value", "_get_value_for_key", "set_value", "is_collection", "is_iterable_but_not_string",
                "is_sequence_but_not_string", "is_generator", "ensure_text_type", "pluck"}
UTILS_TEMPORAL = {"from_timestamp", "from_timestamp_ms", "timestamp", "timestamp_ms", "is_aware",
                  "timedelta_to_microseconds"}

# Short behaviour summaries for undocumented symbols (docstring first line used otherwise).
SUMMARY = {
    "schema._get_fields": "Collect Field instances from a class namespace; Field classes raise TypeError",
    "schema.Schema._serialize": "Serialise one object (or list when many) into dict_class using dump_fields",
    "schema.Schema._deserialize": "Deserialise mapping(s): per-field deserialize, partial, unknown handling, error store",
    "schema.Schema._run_validator": "Call a schema validator and store its errors under the mapped data key",
    "schema.Schema._invoke_dump_processors": "Run dump hooks: per-item then pass_collection",
    "schema.Schema._invoke_load_processors": "Run load hooks: pass_collection then per-item",
    "schema.Schema._invoke_field_validators": "Run @validates methods for each named field (per item when many)",
    "schema.Schema._invoke_schema_validators": "Run @validates_schema methods (collection or per item)",
    "schema.Schema._invoke_processors": "Generic processor loop honouring pass_collection/pass_original",
    "schema.Schema.__init__": "Instantiate schema: copy fields, normalise only/exclude, bind fields, merge error messages",
    "schema.Schema.__repr__": "<ClassName(many=...)>",
    "schema.SchemaMeta.__new__": "Collect declared/inherited/include fields, build opts, set _declared_fields",
    "schema.SchemaMeta.__init__": "Register class in class_registry and resolve hooks",
    "schema.SchemaOpts.__init__": "Read and validate class Meta options with defaults",
    "fields.Field.__init__": "Store common field options, normalise validators/pre_load/post_load, merge error messages",
    "fields.Field.__repr__": "Field repr with main options",
    "fields.Field.__deepcopy__": "deepcopy returns a shallow copy",
    "fields.Field._validate_all": "And(*validators) composite",
    "fields.Field._normalize_processors": "Normalise callable/iterable/None into list; else ValueError",
    "fields.Raw": "Field that applies no formatting",
    "fields._resolve_field_instance": "Instantiate Field class or pass Field instance; else _FieldInstanceResolutionError",
    "fields._BaseFieldKwargs": "TypedDict of common Field keyword arguments (typing only)",
    "validate.URL.RegexMemoizer": "Memoised URL regex builder keyed by (relative, absolute, require_tld)",
    "validate.URL.RegexMemoizer._regex_generator": "Build the URL regex for the given options",
    "error_store.ErrorStore": "Accumulates errors during a load",
    "error_store.ErrorStore.store_error": "Store/merge messages under field name (and index)",
    "error_store.copy_containers": "Recursively copy list/dict error containers",
    "constants._Missing": "Type of the `missing` sentinel",
    "decorators.MarshmallowHook": "Typing helper declaring __marshmallow_hook__",
    "orderedset.OrderedSet": "Insertion-ordered MutableSet",
    "fields.Number.num_type": "Abstract property: numeric type used by _format_num (int/float/Decimal in subclasses)",
    "fields.Mapping.mapping_type": "Abstract property: mapping class produced (dict in Dict)",
    "experimental.context.Context.__enter__": "Set the context variable",
    "experimental.context.Context.__exit__": "Reset the context variable",
}


GENERIC = {
    "__init__": "Constructor of {cls}: stores the options shown in the signature",
    "_repr_args": "Arguments rendered by Validator.__repr__ for {cls}",
    "_format_error": "Build the {cls} error message with str.format placeholders",
    "_make_object_from_format": "Parse a custom-format string with datetime.strptime for {cls}",
    "_deserialize": "{cls} deserialisation (see behaviours)",
    "_serialize": "{cls} serialisation (see behaviours)",
    "_to_string": "String form used when as_string=True",
    "__bool__": "missing is falsy",
    "__len__": "Length (missing: 0; OrderedSet: number of items)",
    "__copy__": "copy.copy returns the singleton",
    "__deepcopy__": "copy.deepcopy returns the same object",
    "__repr__": "repr of {cls}",
    "__contains__": "Membership test",
    "add": "Add element keeping insertion order",
    "discard": "Remove element if present",
    "__iter__": "Iterate in insertion order",
    "__reversed__": "Iterate in reverse insertion order",
    "pop": "Pop last (or first) element; KeyError when empty",
    "__eq__": "Order-sensitive equality vs OrderedSet, set equality otherwise",
    "__call__": "Protocol/abstract call signature of {cls}",
    "dumps": "render_module.dumps protocol",
    "loads": "render_module.loads protocol",
}


def generic_summary(item):
    q = item["qualname"]
    if item["kind"] == "module":
        return f"module {item['module']}"
    if item["kind"] in ("method", "staticmethod", "classmethod", "property"):
        parts = q.split(".")
        tmpl = GENERIC.get(parts[-1])
        if tmpl:
            return tmpl.format(cls=".".join(parts[:-1]))
    if item["kind"] == "function":
        return {"is_aware": "True if datetime has a non-None utcoffset",
                "from_timestamp_ms": "Millisecond POSIX timestamp -> naive UTC datetime",
                "timestamp_ms": "datetime -> millisecond POSIX timestamp (naive treated as UTC)",
                "ensure_text_type": "bytes -> utf-8 str, anything else -> str()"}.get(q, "")
    if item["kind"] == "class" and item["module"] == "marshmallow.types":
        return "typing.Protocol (typing only)"
    return ""


def load_features():
    spec = importlib.util.spec_from_file_location("behaviour_features", HERE / "behaviour_features.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.FEATURES


def classify(item):
    mod = item["module"].removeprefix("marshmallow.") if item["module"] != "marshmallow" else ""
    q = item["qualname"]
    kind = item["kind"]
    cls = q.split(".")[0]
    last = q.split(".")[-1]
    notes = []
    if kind in ("overload",):
        return "typing", "types", "n/a", ["typing.overload stub; runtime behaviour is the final definition"]
    if kind in ("typevar", "type_alias", "class_annotation", "module_annotation"):
        return "typing", "types", "n/a", ["annotation/typing construct; no runtime behaviour (kept in shell for importability)"]
    if kind == "package_data":
        return "packaging", "types", "n/a", []
    if kind == "main_block":
        return "packaging", "orderedset", "n/a", ["script-only demo block"]
    if mod == "":
        return "public-api", "init", "python-api-shell", []
    if mod == "schema":
        if q in NATIVE_SCHEMA:
            return "schema", "schema_native", "native", []
        if q in SCHEMA_CALLBACK:
            return "schema", "schema_native", "python-callback", ["native default; Python callback when overridden by a subclass"]
        if q in ("Schema.dumps", "Schema.loads"):
            return "schema", "schema_shell", "python-callback", ["render_module.dumps/loads called in Python"]
        if q == "Schema.TYPE_MAPPING":
            notes.append("unused internally; public extension point")
        return "schema", "schema_shell", "python-api-shell", notes
    if mod == "fields":
        if kind in ("module", "function", "typevar") or cls in ("_BaseFieldKwargs",):
            return "fields", "field_shell", "python-api-shell", []
        dest = "field_native"
        if cls in TEMPORAL_CLASSES:
            dest = "temporal"
        elif cls in NUMBER_CLASSES:
            dest = "number"
        elif cls in IP_CLASSES:
            dest = "ip"
        elif cls == "UUID":
            dest = "uuid"
        if kind in ("method", "property", "staticmethod") and last in FIELD_HOT | {"_make_object_from_format"}:
            nat = "native"
            if cls in ("Method", "Function") and last in ("_serialize", "_deserialize"):
                nat = "python-callback"
                notes.append("calls user callable / bound schema method")
            if last == "make_error":
                notes.append("message formatting via crates/marshmallow-core::pyformat")
            notes.append("native when the method is the built-in function object; overridden -> Python callback (method-identity check)")
            return "fields", dest, nat, notes
        if kind == "class_attribute":
            if last == "default_error_messages":
                notes.append("error-message table read by the native plan compiler")
            return "fields", dest if dest != "field_native" else "field_shell", "python-api-shell", notes
        if kind == "class":
            notes.append("class stays Python (subclassable); instances compiled to a native plan node")
            return "fields", dest if dest != "field_native" else "field_shell", "python-api-shell", notes
        return "fields", "field_shell", "python-api-shell", notes
    if mod == "validate":
        if kind == "module_constant":
            return "validate", "validate_native", "native", []
        if last == "__call__" and cls == "Validator":
            return "validate", "validate_shell", "n/a", ["abstract"]
        if last == "__call__" and cls == "Predicate":
            return "validate", "validate_native", "python-callback", ["invokes getattr(value, method)(**kwargs)"]
        if last == "__call__" or cls == "URL" and ("RegexMemoizer" in q):
            return "validate", "validate_native", "native", ["native when __call__ is the built-in one; subclasses overriding it run in Python"]
        if last == "_format_error":
            return "validate", "pyformat", "native", []
        return "validate", "validate_shell", "python-api-shell", []
    if mod == "error_store":
        return "errors", "errors", "native", []
    if mod == "exceptions":
        return "errors", "exceptions", "python-api-shell", []
    if mod == "class_registry":
        return "registry", "registry", "python-api-shell", []
    if mod == "decorators":
        return "decorators", "decorators", "python-api-shell", []
    if mod == "utils":
        if q in UTILS_NATIVE:
            return "utils", "utils_native", "native", []
        if q in UTILS_TEMPORAL:
            return "utils", "temporal", "native", []
        return "utils", "utils_shell", "python-api-shell", []
    if mod == "constants":
        return "constants", "constants", "python-api-shell", []
    if mod == "orderedset":
        return "orderedset", "orderedset", "python-api-shell", []
    if mod == "types":
        return "typing", "types", "n/a", ["typing only"]
    if mod.startswith("experimental"):
        return "context", "context", "python-api-shell", []
    return "other", "docs", "n/a", []


def main():
    inv = json.loads((HERE / "python_inventory.json").read_text())
    features = load_features()
    feat_by_symbol: dict = {}
    for i, f in enumerate(features, 1):
        feat_by_symbol.setdefault((f"marshmallow.{f[1]}", f[2]), []).append((f"FEAT-{i:04d}", f[4]))
    rows = []
    for item in inv["items"]:
        category, dest, nat, notes = classify(item)
        key = f"{item['module'].removeprefix('marshmallow.')}.{item['qualname']}"
        related = feat_by_symbol.get((item["module"], item["qualname"]), [])
        summary = SUMMARY.get(key) or item.get("doc") or (related[0][1] if related else "")
        if not summary:
            summary = generic_summary(item)
        if not summary:
            if item["kind"] in ("class_attribute", "module_constant", "alias", "reexport", "runtime_attribute"):
                summary = f"{item['kind'].replace('_', ' ')} = {item.get('value', '')[:200]}"
            else:
                summary = f"{item['kind']} {item['qualname']}"
        n = [f"kind={item['kind']}", f"visibility={item['visibility']}",
             f"test_refs={item.get('test_ref_count', 0)} ({len(item.get('test_functions_referencing', []))} test fns)"]
        if item["kind"] in ("class_attribute", "module_constant", "runtime_attribute") and item.get("value"):
            n.append(f"value={item['value'][:600]}")
        if item.get("notes"):
            n.append(item["notes"])
        n.extend(x for x in notes if x not in n and not (x.startswith("error-message table") and "error-message table" in item.get("notes", "")))
        if related:
            n.append("behaviours: " + ", ".join(fid for fid, _ in related))
        rows.append({
            "id": item["id"],
            "category": category,
            "python_module": item["module"],
            "python_symbol": item["qualname"],
            "python_location": f"{item['file']}:{item['line']}",
            "python_signature": item.get("signature", ""),
            "behaviour_summary": summary,
            "rust_destination": DEST[dest],
            "native_or_callback": nat,
            "status": "UNTESTED",
            "test_evidence": "",
            "notes": "; ".join(n),
        })
    for i, (category, module, symbol, location, summary, dest, nat, notes) in enumerate(features, 1):
        rows.append({
            "id": f"FEAT-{i:04d}",
            "category": f"behaviour:{category}",
            "python_module": f"marshmallow.{module}" if module not in ("-", "") else "-",
            "python_symbol": symbol,
            "python_location": location,
            "python_signature": "",
            "behaviour_summary": summary,
            "rust_destination": DEST[dest],
            "native_or_callback": nat,
            "status": "UNTESTED",
            "test_evidence": "",
            "notes": f"original-suite evidence / probe: {notes}" if notes else "",
        })
    cols = ["id", "category", "python_module", "python_symbol", "python_location", "python_signature",
            "behaviour_summary", "rust_destination", "native_or_callback", "status", "test_evidence", "notes"]
    out = ROOT / "FEATURE_PARITY_MATRIX.csv"
    with out.open("w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=cols)
        w.writeheader()
        w.writerows(rows)
    n_inv = sum(r["id"].startswith("PY-") for r in rows)
    print(f"wrote {out}: {len(rows)} rows ({n_inv} inventory + {len(rows) - n_inv} behavioural features)")


if __name__ == "__main__":
    main()
