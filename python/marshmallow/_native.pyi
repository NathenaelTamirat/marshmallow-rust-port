# Type stub for the ``marshmallow._native`` extension module (crates/marshmallow-py).
#
# Where the engine is not compiled (CPython < 3.12, free-threaded builds, PyPy) the module only
# provides ``AVAILABLE`` (False) and ``UNAVAILABLE_REASON``.

import typing

AVAILABLE: bool
UNAVAILABLE_REASON: str | None

def _init(modules: dict[str, typing.Any], /) -> object: ...
def dump(
    schema: typing.Any, obj: typing.Any, many: bool | None = None
) -> typing.Any: ...
def load(
    schema: typing.Any,
    data: typing.Any,
    many: bool | None = None,
    partial: typing.Any = None,
    unknown: str | None = None,
) -> typing.Any: ...
def do_load(
    schema: typing.Any,
    data: typing.Any,
    many: bool | None = None,
    partial: typing.Any = None,
    unknown: str | None = None,
    postprocess: bool = True,
) -> typing.Any: ...
def validate(
    schema: typing.Any,
    data: typing.Any,
    many: bool | None = None,
    partial: typing.Any = None,
) -> dict[str, list[str]]: ...
def stats() -> dict[str, int]: ...
def reset_stats() -> None: ...
def flush_plans() -> None: ...
def set_eager(eager: bool) -> bool: ...
def plan_info(schema: typing.Any, /) -> dict[str, typing.Any]: ...
def _gc_callback(phase: str, info: dict[str, typing.Any], /) -> None: ...

class SchemaPlan: ...
