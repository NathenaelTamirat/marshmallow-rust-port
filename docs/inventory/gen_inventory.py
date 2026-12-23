#!/usr/bin/env python
"""Generate a complete inventory of the original marshmallow package.

Run with the reference interpreter (CPython with the ORIGINAL marshmallow importable):

    "<root>/.venv-ref/bin/python" docs/inventory/gen_inventory.py

Outputs (next to this script):

* python_inventory.json / python_inventory.csv
    every module, class, function, method, property, staticmethod, classmethod,
    overload, class attribute / annotation, module constant, TypeVar/TypeAlias,
    alias (Str = String ...), re-export (``marshmallow/__init__``) and
    runtime-generated attribute (set by metaclasses / decorators / ABC machinery,
    discovered by ``inspect`` rather than by the AST).
* import_graph.json / import_graph.mmd   module dependency graph (intra-package + stdlib)
* tests_collected.txt                    pytest node ids of the original test-suite
* test_inventory.csv                     every test function (AST) with line + parametrisation

Completeness is verified by cross-checking the AST inventory against ``inspect``
introspection of the imported modules; any discrepancy is printed and makes the
script exit with status 1.
"""

from __future__ import annotations

import ast
import csv
import importlib
import inspect
import json
import os
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent  # <root>
ORIG = Path(os.environ.get("MARSHMALLOW_ORIG", ROOT.parent / "marshmallow")).resolve()
SRC = ORIG / "src"
PKG = SRC / "marshmallow"
TESTS = ORIG / "tests"

# Attributes that CPython / typing / abc create on every class; they carry no
# marshmallow behaviour and are excluded from the runtime cross-check.
BOILERPLATE = {
    "__dict__", "__weakref__", "__module__", "__doc__", "__qualname__",
    "__annotations__", "__parameters__", "__orig_bases__", "_abc_impl",
    "__abstractmethods__", "__firstlineno__", "__static_attributes__",
    "__slotnames__", "__protocol_attrs__", "__non_callable_proto_members__",
    "_is_protocol", "_is_runtime_protocol", "__callable_proto_members_only__",
    "__annotate__", "__annotate_func__", "__annotations_cache__",
    "__type_params__", "__total__", "__required_keys__", "__optional_keys__",
    "__readonly_keys__", "__mutable_keys__", "__orig_class__", "__classcell__",
}
# Protocol classes get these injected by typing.Protocol machinery.
PROTOCOL_INJECTED = {"__init__", "__subclasshook__"}


def first_doc_line(node_or_obj) -> str:
    if isinstance(node_or_obj, ast.AST):
        doc = ast.get_docstring(node_or_obj) if isinstance(
            node_or_obj, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef, ast.Module)
        ) else None
    else:
        doc = inspect.getdoc(node_or_obj)
    if not doc:
        return ""
    return doc.strip().splitlines()[0].strip()


def ast_signature(fn: ast.FunctionDef) -> str:
    return f"({ast.unparse(fn.args)})" + (f" -> {ast.unparse(fn.returns)}" if fn.returns else "")


def safe_repr(value, limit=400) -> str:
    try:
        r = repr(value)
    except Exception as exc:  # pragma: no cover
        r = f"<repr failed: {exc!r}>"
    r = re.sub(r" at 0x[0-9a-f]+", "", r)
    return r if len(r) <= limit else r[: limit - 3] + "..."


def decorator_names(fn) -> list[str]:
    out = []
    for d in fn.decorator_list:
        target = d.func if isinstance(d, ast.Call) else d
        out.append(ast.unparse(target))
    return out


def visibility(qualname: str, module: str) -> str:
    parts = qualname.split(".")
    last = parts[-1]
    if last.startswith("__") and last.endswith("__"):
        vis = "dunder"
    elif any(p.startswith("_") and not (p.startswith("__") and p.endswith("__")) for p in parts):
        vis = "private"
    else:
        vis = "public"
    if vis == "public" and module in ("marshmallow.class_registry", "marshmallow.error_store"):
        vis = "public (module documented as private API)"
    if vis == "public" and module == "marshmallow.types":
        vis = "public (provisional typing-only module)"
    return vis


class Inventory:
    def __init__(self):
        self.items: list[dict] = []
        self.keys: set[tuple[str, str, str]] = set()

    def add(self, **kw):
        key = (kw["module"], kw["qualname"], kw["kind"])
        if kw["kind"] == "overload":
            key = (*key, kw["line"])
        if key in self.keys:
            return
        self.keys.add(key)
        kw.setdefault("signature", "")
        kw.setdefault("doc", "")
        kw.setdefault("value", "")
        kw.setdefault("decorators", [])
        kw.setdefault("notes", "")
        kw.setdefault("source", "ast")
        kw["visibility"] = visibility(kw["qualname"], kw["module"]) if kw["kind"] != "module" else (
            "private" if kw["module"].rsplit(".", 1)[-1].startswith("_") and not kw["module"].endswith("__init__") else "public"
        )
        self.items.append(kw)


def module_name_for(path: Path) -> str:
    rel = path.relative_to(SRC).with_suffix("")
    parts = list(rel.parts)
    if parts[-1] == "__init__":
        parts = parts[:-1]
    return ".".join(parts)


def resolve_runtime(module_obj, qualname: str):
    obj = module_obj
    for part in qualname.split("."):
        if isinstance(obj, type) and part.startswith("__") and not part.endswith("__"):
            part = f"_{obj.__name__.lstrip('_')}{part}"  # private name mangling
        if isinstance(obj, type):
            # use __dict__ to get the raw descriptor (staticmethod/property/...)
            for klass in [obj]:
                if part in klass.__dict__:
                    obj = klass.__dict__[part]
                    break
            else:
                obj = getattr(obj, part)
        else:
            obj = getattr(obj, part)
    return obj


def runtime_signature(raw) -> str:
    target = raw
    if isinstance(raw, (staticmethod, classmethod)):
        target = raw.__func__
    elif isinstance(raw, property):
        target = raw.fget
    try:
        return str(inspect.signature(target))
    except (TypeError, ValueError):
        return ""


def walk_class(inv: Inventory, mod: str, rel: str, cls: ast.ClassDef, prefix: str, runtime_mod):
    qual = f"{prefix}{cls.name}"
    bases = [ast.unparse(b) for b in cls.bases]
    kws = [f"{k.arg}={ast.unparse(k.value)}" for k in cls.keywords]
    sig = ""
    try:
        sig = runtime_signature(resolve_runtime(runtime_mod, qual))
    except Exception:
        pass
    inv.add(module=mod, qualname=qual, name=cls.name, kind="class", file=rel, line=cls.lineno,
            signature=sig, doc=first_doc_line(cls), decorators=decorator_names(cls),
            notes=f"bases=({', '.join(bases + kws)})")
    seen_defs: Counter = Counter(
        n.name for n in cls.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))
    )
    for node in cls.body:
        if isinstance(node, ast.ClassDef):
            walk_class(inv, mod, rel, node, qual + ".", runtime_mod)
        elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            decos = decorator_names(node)
            fq = f"{qual}.{node.name}"
            if "typing.overload" in decos or "overload" in decos:
                inv.add(module=mod, qualname=fq, name=node.name, kind="overload", file=rel,
                        line=node.lineno, signature=ast_signature(node), decorators=decos,
                        doc=first_doc_line(node), notes="typing-only overload stub; runtime uses final definition")
                continue
            if "property" in decos:
                kind = "property"
            elif "staticmethod" in decos:
                kind = "staticmethod"
            elif "classmethod" in decos:
                kind = "classmethod"
            else:
                kind = "method"
            notes = []
            if any(d.endswith("abstractmethod") for d in decos):
                notes.append("abstract")
            if any(d.endswith(".setter") for d in decos):
                kind = "property_setter"
            sig = ""
            try:
                sig = runtime_signature(resolve_runtime(runtime_mod, fq))
            except Exception:
                sig = ""
            inv.add(module=mod, qualname=fq, name=node.name, kind=kind, file=rel, line=node.lineno,
                    signature=sig or ast_signature(node), doc=first_doc_line(node), decorators=decos,
                    notes="; ".join(notes))
        elif isinstance(node, (ast.Assign, ast.AnnAssign)):
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            for t in targets:
                if not isinstance(t, ast.Name):
                    continue
                fq = f"{qual}.{t.id}"
                has_value = not (isinstance(node, ast.AnnAssign) and node.value is None)
                kind = "class_attribute" if has_value else "class_annotation"
                value = ""
                try:
                    if has_value:
                        rt_cls = resolve_runtime(runtime_mod, qual)
                        value = safe_repr(rt_cls.__dict__[t.id], 2000)
                except Exception:
                    value = ast.unparse(node.value) if has_value else ""
                ann = ast.unparse(node.annotation) if isinstance(node, ast.AnnAssign) else ""
                notes = f"annotation={ann}" if ann else ""
                if t.id in ("default_error_messages", "_default_error_messages", "error_messages"):
                    notes = (notes + "; " if notes else "") + "error-message table"
                inv.add(module=mod, qualname=fq, name=t.id, kind=kind, file=rel, line=node.lineno,
                        value=value, notes=notes)
    return seen_defs


def walk_module(inv: Inventory, path: Path, graph: dict):
    mod = module_name_for(path)
    rel = str(path.relative_to(ORIG))
    tree = ast.parse(path.read_text(), filename=str(path))
    runtime_mod = importlib.import_module(mod)
    inv.add(module=mod, qualname=mod, name=mod.rsplit(".", 1)[-1], kind="module", file=rel, line=1,
            doc=first_doc_line(tree), notes=f"{len(path.read_text().splitlines())} lines")

    deps = graph.setdefault(mod, {"internal": set(), "stdlib": set(), "type_checking_only": set()})

    def record_import(node, tc_only):
        names = []
        if isinstance(node, ast.Import):
            names = [a.name for a in node.names]
        else:
            if node.level:
                base = mod if path.name == "__init__.py" else mod.rsplit(".", 1)[0]
                for _ in range(node.level - 1):
                    base = base.rsplit(".", 1)[0]
                modname = f"{base}.{node.module}" if node.module else base
            else:
                modname = node.module or ""
            if modname == "marshmallow" or (modname.startswith("marshmallow") and node.module is None):
                names = [f"{modname}.{a.name}" for a in node.names]
            else:
                names = [modname]
        for n in names:
            if n.startswith("marshmallow"):
                # collapse "marshmallow.fields" style names and drop symbols
                cand = n
                while cand and cand not in ALL_MODULES:
                    cand = cand.rsplit(".", 1)[0] if "." in cand else ""
                n = cand or n
                (deps["type_checking_only"] if tc_only else deps["internal"]).add(n)
            elif n != "__future__":
                deps["stdlib"].add(n)

    # imports (distinguish TYPE_CHECKING blocks and function-local imports)
    for node in tree.body:
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            record_import(node, False)
        elif isinstance(node, ast.If) and "TYPE_CHECKING" in ast.unparse(node.test):
            for sub in node.body:
                if isinstance(sub, (ast.Import, ast.ImportFrom)):
                    record_import(sub, True)
    for node in ast.walk(tree):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            for sub in ast.walk(node):
                if isinstance(sub, (ast.Import, ast.ImportFrom)):
                    before = set(deps["internal"])
                    record_import(sub, False)
                    for added in deps["internal"] - before:
                        deps.setdefault("deferred", set()).add(added)

    defined_top = set()
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            defined_top.add(node.name)
            walk_class(inv, mod, rel, node, f"", runtime_mod)
        elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            defined_top.add(node.name)
            decos = decorator_names(node)
            if "typing.overload" in decos or "overload" in decos:
                inv.add(module=mod, qualname=node.name, name=node.name, kind="overload", file=rel,
                        line=node.lineno, signature=ast_signature(node), decorators=decos,
                        doc=first_doc_line(node), notes="typing-only overload stub; runtime uses final definition")
                continue
            sig = runtime_signature(getattr(runtime_mod, node.name, None)) or ast_signature(node)
            inv.add(module=mod, qualname=node.name, name=node.name, kind="function", file=rel,
                    line=node.lineno, signature=sig, doc=first_doc_line(node), decorators=decos)
        elif isinstance(node, (ast.Assign, ast.AnnAssign)):
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            value_node = node.value
            for t in targets:
                if not isinstance(t, ast.Name):
                    continue
                name = t.id
                ann = ast.unparse(node.annotation) if isinstance(node, ast.AnnAssign) else ""
                rt = getattr(runtime_mod, name, None)
                if isinstance(value_node, ast.Name) and value_node.id in defined_top:
                    kind = "alias"
                    notes = f"alias of {value_node.id}"
                elif isinstance(value_node, ast.Call) and ast.unparse(value_node.func).endswith("TypeVar"):
                    kind = "typevar"
                    notes = ""
                elif "TypeAlias" in ann or (
                    isinstance(value_node, (ast.BinOp, ast.Subscript, ast.Attribute))
                    and ast.unparse(value_node).startswith("typing.")
                ):
                    kind = "type_alias"
                    notes = f"annotation={ann}" if ann else ""
                elif name == "__all__":
                    kind = "module_constant"
                    notes = "public export list"
                else:
                    kind = "module_constant"
                    notes = f"annotation={ann}" if ann else ""
                if isinstance(node, ast.AnnAssign) and node.value is None:
                    kind = "module_annotation"
                defined_top.add(name)
                inv.add(module=mod, qualname=name, name=name, kind=kind, file=rel, line=node.lineno,
                        value=safe_repr(rt, 2000), notes=notes)
        elif isinstance(node, ast.ImportFrom) and path.name == "__init__.py" and mod == "marshmallow":
            for a in node.names:
                nm = a.asname or a.name
                inv.add(module=mod, qualname=nm, name=nm, kind="reexport", file=rel, line=node.lineno,
                        value=safe_repr(getattr(runtime_mod, nm, None)),
                        notes=f"re-exported from {'.' * node.level}{node.module or ''}")
        elif isinstance(node, ast.If) and ast.unparse(node.test) == "__name__ == '__main__'":
            inv.add(module=mod, qualname="__main__", name="__main__", kind="main_block", file=rel,
                    line=node.lineno, notes="demo block executed only when the module is run as a script")
    return mod, runtime_mod


def runtime_crosscheck(inv: Inventory, modules: dict) -> list[str]:
    """Compare AST inventory with inspect-based introspection. Adds runtime-only
    attributes (e.g. metaclass-set ``_declared_fields``/``opts``/``_hooks``) as
    ``runtime_attribute`` items and returns a list of problems."""
    problems = []
    ast_names = {(i["module"], i["qualname"]) for i in inv.items}
    annotation_only = {(i["module"], i["qualname"]) for i in inv.items if i["kind"] == "class_annotation"} - {
        (i["module"], i["qualname"]) for i in inv.items if i["kind"] != "class_annotation"}
    for mod, rmod in modules.items():
        # module-level
        for name, obj in vars(rmod).items():
            if name.startswith("__") and name.endswith("__") and name != "__all__":
                continue
            defined_here = getattr(obj, "__module__", None) == mod and (inspect.isclass(obj) or inspect.isfunction(obj))
            if defined_here and (mod, name) not in ast_names and (mod, getattr(obj, "__qualname__", name)) not in ast_names:
                problems.append(f"runtime-only module member {mod}.{name}")
        # classes defined in module (including nested)
        stack = [(name, obj) for name, obj in vars(rmod).items()
                 if inspect.isclass(obj) and obj.__module__ == mod and obj.__qualname__ == name]
        while stack:
            qual, cls = stack.pop()
            if (mod, qual) not in ast_names:
                problems.append(f"class {mod}.{qual} missing from AST inventory")
            is_protocol = getattr(cls, "_is_protocol", False)
            for attr, raw in vars(cls).items():
                if attr in BOILERPLATE:
                    continue
                if is_protocol and attr in PROTOCOL_INJECTED:
                    continue
                mangle_prefix = f"_{cls.__name__.lstrip('_')}__"
                if attr.startswith(mangle_prefix) and not attr.endswith("__"):
                    attr = "__" + attr[len(mangle_prefix):]  # undo private name mangling
                fq = f"{qual}.{attr}"
                if inspect.isclass(raw) and raw.__qualname__ == fq:
                    stack.append((fq, raw))
                    continue
                if (mod, fq) in ast_names and (mod, fq) not in annotation_only:
                    continue
                # runtime-generated attribute: record it
                origin = "set at class creation by SchemaMeta (annotation-only or default in source)" if attr in ("_declared_fields", "opts", "_hooks") else \
                    "implicitly set to None because __eq__ is defined without __hash__ (instances unhashable)" if attr == "__hash__" else \
                    "runtime-generated"
                inv.add(module=mod, qualname=fq, name=attr, kind="runtime_attribute", file=inv_file(inv, mod),
                        line=0, value=safe_repr(raw, 2000), notes=origin, source="inspect")
        # AST items that do not exist at runtime
    for item in inv.items:
        if item["kind"] in ("module", "overload", "main_block", "class_annotation", "module_annotation",
                            "package_data"):
            continue
        rmod = modules.get(item["module"])
        try:
            resolve_runtime(rmod, item["qualname"])
        except Exception:
            problems.append(f"AST item without runtime object: {item['module']}.{item['qualname']} ({item['kind']})")
    return problems


def inv_file(inv, mod):
    for i in inv.items:
        if i["module"] == mod and i["kind"] == "module":
            return i["file"]
    return ""


# ---------------------------------------------------------------- tests ----
def collect_test_functions():
    tests = []
    for path in sorted(TESTS.rglob("*.py")):
        rel = str(path.relative_to(ORIG))
        src = path.read_text()
        tree = ast.parse(src)
        mypy_case = "mypy_test_cases" in rel

        def visit(body, prefix):
            for node in body:
                if isinstance(node, ast.ClassDef):
                    visit(node.body, prefix + node.name + "::")
                elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and (
                    node.name.startswith("test") or mypy_case
                ):
                    params = sum(
                        1 for d in node.decorator_list
                        if "parametrize" in ast.unparse(d)
                    )
                    tests.append({
                        "file": rel, "id": f"{rel}::{prefix}{node.name}", "name": node.name,
                        "line": node.lineno, "parametrize_decorators": params,
                        "source": ast.get_source_segment(src, node) or "",
                        "mypy_case": mypy_case,
                    })
        visit(tree.body, "")
    return tests


def test_refs(inv: Inventory, tests: list[dict]):
    files = {p: p.read_text() for p in TESTS.rglob("*.py")}
    cache = {}
    for item in inv.items:
        name = item["name"]
        if item["kind"] == "module":
            pat = re.compile(r"\b" + re.escape(item["qualname"]) + r"\b|\bfrom marshmallow(\.\w+)? import\b.*\b" + re.escape(name) + r"\b")
        else:
            pat = re.compile(r"(?<![\w])" + re.escape(name) + r"(?![\w])")
        if name in cache and item["kind"] != "module":
            item.update(cache[name])
            continue
        total = 0
        per_file = {}
        for p, text in files.items():
            if "mypy_test_cases" in str(p):
                continue
            c = len(pat.findall(text))
            if c:
                per_file[p.name] = c
                total += c
        mypy = sum(len(pat.findall(t)) for p, t in files.items() if "mypy_test_cases" in str(p))
        tnames = [t["id"] for t in tests if not t["mypy_case"] and pat.search(t["source"])]
        res = {"test_ref_count": total, "test_ref_files": per_file, "mypy_case_refs": mypy,
               "test_functions_referencing": tnames}
        if item["kind"] != "module":
            cache[name] = res
        item.update(res)


def main() -> int:
    if not PKG.is_dir():
        print(f"original package not found at {PKG}", file=sys.stderr)
        return 2
    sys.path.insert(0, str(SRC))
    import marshmallow  # noqa: F401

    if Path(marshmallow.__file__).resolve().parent != PKG.resolve():
        print(f"WARNING: imported marshmallow from {marshmallow.__file__}, expected {PKG}")

    global ALL_MODULES
    paths = sorted(PKG.rglob("*.py"))
    ALL_MODULES = {module_name_for(p) for p in paths}
    inv = Inventory()
    graph: dict = {}
    modules = {}
    for p in paths:
        mod, rmod = walk_module(inv, p, graph)
        modules[mod] = rmod
    # non-Python package data
    for p in sorted(PKG.rglob("*")):
        if p.is_file() and p.suffix not in (".py", ".pyc"):
            inv.add(module="marshmallow", qualname=p.name, name=p.name, kind="package_data",
                    file=str(p.relative_to(ORIG)), line=0,
                    notes="PEP 561 marker (no runtime behaviour)" if p.name == "py.typed" else "package data")

    problems = runtime_crosscheck(inv, modules)

    # inspect-based counts per module for the summary
    inspect_counts = {}
    for mod, rmod in modules.items():
        classes = list({id(o): o for _, o in inspect.getmembers(rmod, inspect.isclass)
                        if o.__module__ == mod}.values())
        funcs = list({id(o): o for _, o in inspect.getmembers(rmod, inspect.isfunction)
                      if o.__module__ == mod}.values())
        members = 0
        stack = list(classes)
        nested = 0
        while stack:
            c = stack.pop()
            for a, raw in vars(c).items():
                if a in BOILERPLATE or (getattr(c, "_is_protocol", False) and a in PROTOCOL_INJECTED):
                    continue
                if inspect.isclass(raw) and raw.__qualname__ == f"{c.__qualname__}.{a}":
                    stack.append(raw)
                    nested += 1
                    continue
                members += 1
        inspect_counts[mod] = {"classes": len(classes) + nested, "functions": len(funcs), "class_members": members}
    ast_counts = defaultdict(Counter)
    for i in inv.items:
        ast_counts[i["module"]][i["kind"]] += 1
    for mod, ic in inspect_counts.items():
        ac = ast_counts[mod]
        if ic["classes"] != ac["class"]:
            problems.append(f"{mod}: inspect classes={ic['classes']} inventory classes={ac['class']}")
        inv_funcs = ac["function"]
        if ic["functions"] != inv_funcs:
            problems.append(f"{mod}: inspect functions={ic['functions']} inventory functions={inv_funcs}")
        inv_members = sum(ac[k] for k in ("method", "property", "staticmethod", "classmethod",
                                            "class_attribute", "runtime_attribute", "property_setter"))
        if ic["class_members"] != inv_members:
            problems.append(f"{mod}: inspect class members={ic['class_members']} inventory={inv_members}")

    tests = collect_test_functions()
    test_refs(inv, tests)

    # ---- write outputs
    inv.items.sort(key=lambda i: (i["module"], i["line"], i["qualname"], i["kind"]))
    for n, i in enumerate(inv.items, 1):
        i["id"] = f"PY-{n:04d}"
    # Keep the generated files machine-independent: never embed the local checkout path.
    for i in inv.items:
        if isinstance(i.get("value"), str):
            i["value"] = i["value"].replace(str(ORIG), "<original>")
    summary = {
        "original_repo": "<original>",
        "python": sys.version,
        "marshmallow_version": getattr(marshmallow, "__version__", None) or _dist_version(),
        "counts_by_kind": dict(Counter(i["kind"] for i in inv.items)),
        "counts_by_module": {m: dict(c) for m, c in sorted(ast_counts.items())},
        "inspect_counts": inspect_counts,
        "crosscheck_problems": problems,
        "total_items": len(inv.items),
        "test_functions": len([t for t in tests if not t["mypy_case"]]),
    }
    (HERE / "python_inventory.json").write_text(json.dumps({"summary": summary, "items": inv.items},
                                                           indent=1, default=str))
    cols = ["id", "module", "qualname", "kind", "visibility", "file", "line", "signature", "doc",
            "decorators", "value", "notes", "source", "test_ref_count", "test_ref_files",
            "mypy_case_refs", "n_test_functions_referencing", "sample_test_functions"]
    with (HERE / "python_inventory.csv").open("w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=cols)
        w.writeheader()
        for i in inv.items:
            row = {c: i.get(c, "") for c in cols}
            row["decorators"] = " ".join(i["decorators"])
            row["test_ref_files"] = ";".join(f"{k}:{v}" for k, v in sorted(i.get("test_ref_files", {}).items()))
            row["n_test_functions_referencing"] = len(i.get("test_functions_referencing", []))
            row["sample_test_functions"] = " | ".join(i.get("test_functions_referencing", [])[:5])
            row["value"] = (i["value"] or "")[:300]
            w.writerow(row)

    # import graph
    gjson = {m: {k: sorted(v) for k, v in d.items()} for m, d in sorted(graph.items())}
    (HERE / "import_graph.json").write_text(json.dumps(gjson, indent=1))
    lines = ["graph LR"]
    for m, d in sorted(graph.items()):
        for dep in sorted(d["internal"]):
            if dep == m:
                continue
            style = "-.->|deferred|" if dep in d.get("deferred", set()) else "-->"
            lines.append(f"  {m.replace('.', '_')}[{m}] {style} {dep.replace('.', '_')}[{dep}]")
        for dep in sorted(d["type_checking_only"]):
            lines.append(f"  {m.replace('.', '_')}[{m}] -.->|TYPE_CHECKING| {dep.replace('.', '_')}[{dep}]")
    (HERE / "import_graph.mmd").write_text("\n".join(lines) + "\n")

    # tests
    with (HERE / "test_inventory.csv").open("w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["test_id", "file", "line", "parametrize_decorators", "mypy_case"])
        for t in tests:
            w.writerow([t["id"], t["file"], t["line"], t["parametrize_decorators"], t["mypy_case"]])
    try:
        out = subprocess.run(
            [sys.executable, "-m", "pytest", "--collect-only", "-q", "-p", "no:cacheprovider", "tests"],
            cwd=ORIG, capture_output=True, text=True, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"},
            timeout=300,
        )
        ids = [ln for ln in out.stdout.splitlines() if "::" in ln]
        (HERE / "tests_collected.txt").write_text("\n".join(ids) + "\n")
        summary["pytest_collected"] = len(ids)
    except Exception as exc:  # pragma: no cover
        summary["pytest_collected"] = f"failed: {exc}"

    # ---- print summary
    print(f"Original repo : {ORIG}")
    print(f"Interpreter   : {sys.version.split()[0]} ({sys.executable})")
    print(f"Total items   : {len(inv.items)}")
    for k, v in sorted(summary["counts_by_kind"].items(), key=lambda kv: -kv[1]):
        print(f"  {k:20s} {v}")
    print("Per-module inspect cross-check (inspect vs inventory):")
    for mod, ic in inspect_counts.items():
        ac = ast_counts[mod]
        inv_members = sum(ac[k] for k in ("method", "property", "staticmethod", "classmethod",
                                            "class_attribute", "runtime_attribute", "property_setter"))
        print(f"  {mod:35s} classes {ic['classes']:3d}/{ac['class']:3d}  functions {ic['functions']:3d}/{ac['function']:3d}"
              f"  class-members {ic['class_members']:3d}/{inv_members:3d}")
    print(f"Test functions (AST): {summary['test_functions']}  pytest-collected node ids: {summary['pytest_collected']}")
    untested = [i for i in inv.items if i.get("test_ref_count", 0) == 0 and i["kind"] not in ("overload", "module")]
    print(f"Items never referenced by name in tests/: {len(untested)}")
    if problems:
        print("CROSS-CHECK PROBLEMS:")
        for p in problems:
            print("  -", p)
        return 1
    print("Cross-check OK: every runtime class/function/class member is in the inventory and vice versa.")
    return 0


def _dist_version():
    try:
        import importlib.metadata as md
        return md.version("marshmallow")
    except Exception:
        return None


ALL_MODULES: set = set()

if __name__ == "__main__":
    sys.exit(main())
