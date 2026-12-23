#!/usr/bin/env python
"""Generate ``difftest/_ref/marshmallow_ref`` from the original marshmallow source.

The reference package is a verbatim copy of the original marshmallow 4.4.0 sources
with every *import statement* that references the top-level ``marshmallow``
package rewritten to ``marshmallow_ref``.  String literals (error messages such as
``"... instance of marshmallow.fields.Field."``, the ``<marshmallow.missing>`` repr,
``__marshmallow_hook__`` attribute names) are intentionally left untouched so that
both implementations produce byte-identical messages.

The rewrite is token based (``tokenize``): only NAME tokens equal to ``marshmallow``
that are the first dotted component of a module path inside an ``import`` / ``from``
statement are changed.  The result is verified with ``ast``: after rewriting, no
``Import``/``ImportFrom`` node may reference ``marshmallow`` and every original import
must map 1:1 onto a rewritten one.

A stamp file (``_ref/STAMP``) records a hash of the source tree and of this script;
``ensure_ref()`` regenerates the package only when the stamp is missing/out of date.

Usage::

    python difftest/make_ref.py [--src PATH] [--force]
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import io
import os
import shutil
import sys
import tokenize
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROJECT_ROOT = HERE.parent
DEFAULT_SRC = PROJECT_ROOT.parent / "marshmallow" / "src" / "marshmallow"
REF_ROOT = HERE / "_ref"
REF_PKG = REF_ROOT / "marshmallow_ref"
STAMP = REF_ROOT / "STAMP"

OLD = "marshmallow"
NEW = "marshmallow_ref"


def _iter_sources(src: Path):
    for path in sorted(src.rglob("*")):
        if "__pycache__" in path.parts:
            continue
        if path.is_file():
            yield path


def source_hash(src: Path) -> str:
    h = hashlib.sha256()
    h.update(Path(__file__).read_bytes())
    for path in _iter_sources(src):
        h.update(str(path.relative_to(src)).encode())
        h.update(b"\0")
        h.update(path.read_bytes())
        h.update(b"\0")
    return h.hexdigest()


def rewrite_imports(code: str) -> tuple[str, int]:
    """Rewrite ``marshmallow`` -> ``marshmallow_ref`` in import statements only.

    Returns the new source and the number of rewritten tokens.
    """
    tokens = list(tokenize.generate_tokens(io.StringIO(code).readline))
    out = []
    n = 0
    # State machine over logical lines.
    in_import = False  # inside an import statement
    kind = None  # "import" or "from"
    expect_module = False  # next NAME is the first component of a module path
    seen_import_kw_in_from = False
    prev_sig = None  # previous significant token
    for tok in tokens:
        ttype, tstr = tok.type, tok.string
        if ttype in (tokenize.NEWLINE, tokenize.ENDMARKER) or (
            ttype == tokenize.OP and tstr == ";"
        ):
            in_import = False
            kind = None
            expect_module = False
            seen_import_kw_in_from = False
            out.append(tok)
            prev_sig = tok
            continue
        if ttype in (tokenize.NL, tokenize.COMMENT, tokenize.INDENT, tokenize.DEDENT):
            out.append(tok)
            continue
        at_stmt_start = prev_sig is None or (
            prev_sig.type in (tokenize.NEWLINE, tokenize.INDENT, tokenize.DEDENT)
            or (prev_sig.type == tokenize.OP and prev_sig.string in (";", ":"))
        )
        if ttype == tokenize.NAME and tstr in ("import", "from") and not in_import:
            if at_stmt_start:
                in_import = True
                kind = tstr
                expect_module = True
                out.append(tok)
                prev_sig = tok
                continue
        if in_import:
            if kind == "from":
                if ttype == tokenize.NAME and tstr == "import":
                    seen_import_kw_in_from = True
                    expect_module = False
                elif (
                    not seen_import_kw_in_from
                    and expect_module
                    and ttype == tokenize.NAME
                ):
                    if tstr == OLD:
                        tok = tok._replace(string=NEW)
                        n += 1
                    expect_module = False
                elif ttype == tokenize.OP and tstr == "." and not seen_import_kw_in_from:
                    # relative import dots: keep expecting module name
                    if prev_sig is not None and prev_sig.string in ("from", "."):
                        expect_module = True
            else:  # plain import a.b as c, d
                if ttype == tokenize.NAME and expect_module:
                    if tstr == OLD:
                        tok = tok._replace(string=NEW)
                        n += 1
                    expect_module = False
                elif ttype == tokenize.OP and tstr == ",":
                    expect_module = True
        out.append(tok)
        prev_sig = tok
    return _untokenize_preserving(code, tokens, out), n


def _untokenize_preserving(code: str, old_tokens, new_tokens) -> str:
    """Apply token string replacements to the original text, preserving layout."""
    lines = code.splitlines(keepends=True)
    # Collect replacements as (row, col, old_len, new_str); rows are 1-based.
    repl = []
    for a, b in zip(old_tokens, new_tokens, strict=True):
        if a.string != b.string:
            (row, col) = a.start
            repl.append((row, col, len(a.string), b.string))
    for row, col, old_len, new in sorted(repl, reverse=True):
        line = lines[row - 1]
        assert line[col : col + old_len] == OLD, (row, col, line)
        lines[row - 1] = line[:col] + new + line[col + old_len :]
    return "".join(lines)


def _import_modules(tree: ast.AST) -> list[str]:
    mods = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            mods.extend(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom):
            mods.append("." * node.level + (node.module or ""))
    return mods


def verify(original: str, rewritten: str, path: Path) -> None:
    old_mods = _import_modules(ast.parse(original))
    new_mods = _import_modules(ast.parse(rewritten))
    if len(old_mods) != len(new_mods):
        raise RuntimeError(f"{path}: import count changed")
    for a, b in zip(old_mods, new_mods, strict=True):
        root_a = a.split(".")[0]
        root_b = b.split(".")[0]
        if root_a == OLD:
            if root_b != NEW or b[len(NEW) :] != a[len(OLD) :]:
                raise RuntimeError(f"{path}: bad rewrite {a!r} -> {b!r}")
        elif a != b:
            raise RuntimeError(f"{path}: unrelated import changed {a!r} -> {b!r}")
    for m in new_mods:
        if m.split(".")[0] == OLD:
            raise RuntimeError(f"{path}: un-rewritten import {m!r}")
    # Everything except the rewritten import names must be identical.
    if rewritten.replace(NEW, OLD) != original.replace(NEW, OLD):
        raise RuntimeError(f"{path}: non-import text changed")


def generate(src: Path = DEFAULT_SRC, *, force: bool = False, quiet: bool = False) -> Path:
    src = Path(src).resolve()
    if not (src / "__init__.py").exists():
        raise FileNotFoundError(f"reference source not found: {src}")
    digest = source_hash(src)
    if not force and STAMP.exists() and STAMP.read_text().strip() == digest and REF_PKG.exists():
        return REF_PKG
    tmp = REF_ROOT / "marshmallow_ref.tmp"
    if tmp.exists():
        shutil.rmtree(tmp)
    total = 0
    for path in _iter_sources(src):
        rel = path.relative_to(src)
        dest = tmp / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        if path.suffix == ".py":
            original = path.read_text(encoding="utf-8")
            rewritten, n = rewrite_imports(original)
            verify(original, rewritten, path)
            total += n
            dest.write_text(rewritten, encoding="utf-8")
        else:
            shutil.copy2(path, dest)
    if REF_PKG.exists():
        shutil.rmtree(REF_PKG)
    tmp.rename(REF_PKG)
    STAMP.write_text(digest + "\n")
    (REF_ROOT / "SOURCE").write_text(str(src) + "\n")
    if not quiet:
        print(f"generated {REF_PKG} ({total} import tokens rewritten) from {src}")
    return REF_PKG


def verify_import() -> None:
    """Import the generated package in a clean interpreter and make sure it never
    touches the ``marshmallow`` package."""
    import subprocess

    code = (
        "import sys; sys.path.insert(0, %r)\n"
        "import marshmallow_ref, marshmallow_ref.fields, marshmallow_ref.schema, "
        "marshmallow_ref.validate, marshmallow_ref.experimental.context\n"
        "bad = [m for m in sys.modules if m == 'marshmallow' or m.startswith('marshmallow.')]\n"
        "assert not bad, bad\n"
        "assert marshmallow_ref.fields.ValidationError is marshmallow_ref.ValidationError\n"
        "print('ok')\n"
    ) % str(REF_ROOT)
    out = subprocess.run(
        [sys.executable, "-c", code], capture_output=True, text=True, cwd=str(REF_ROOT), check=False
    )
    if out.returncode != 0 or out.stdout.strip() != "ok":
        raise RuntimeError(f"marshmallow_ref import verification failed:\n{out.stdout}\n{out.stderr}")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--src", default=os.environ.get("MARSHMALLOW_REF_SRC", str(DEFAULT_SRC)))
    ap.add_argument("--force", action="store_true")
    args = ap.parse_args(argv)
    generate(Path(args.src), force=args.force)
    verify_import()
    print("verified: marshmallow_ref imports without touching marshmallow")
    return 0


if __name__ == "__main__":
    sys.exit(main())
