"""Run the native regression tests with first-use tiering disabled.

By default the engine runs the first call of every schema class on the Python path and
compiles plans from the second call on (see "first-use tiering" in
crates/marshmallow-py/src/engine.rs). Most tests here define a schema and call it once, so
they would otherwise only exercise the Python path. Tiering itself is tested explicitly
(``test_native_regressions.py::test_first_use_*``), with eager mode switched off.
"""

from marshmallow import schema

if schema._NATIVE:
    from marshmallow import _native

    _native.set_eager(True)  # noqa: FBT003
