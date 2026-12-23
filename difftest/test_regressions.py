"""Replay every minimised failing case saved in ``difftest/regressions/*.json``.

Files are produced automatically by the property tests (``test_property.py``) when
Hypothesis finds and shrinks a port-vs-reference difference.  They are permanent:
a fixed bug stays covered.  The format is ``{"kind": <runner>, "case": <tagged JSON>}``
(see ``codec.py``).  Hand-written cases may be added the same way.
"""

from __future__ import annotations

import pytest

import codec
import test_property

CASES = codec.load_regressions()


@pytest.mark.parametrize(
    "name,kind,case", CASES or [pytest.param(None, None, None, marks=pytest.mark.skip(reason="no regression files"))],
    ids=[c[0] for c in CASES] or ["none"],
)
def test_replay_regression(name, kind, case):
    test_property.check_case(kind, case)


def test_codec_roundtrip():
    import datetime as dt
    import decimal
    import math
    import uuid
    import zoneinfo

    import values as V

    samples = [None, True, 1, 10**400, 1.5, -0.0, float("inf"), "$x", "s", b"\xff", decimal.Decimal("1.10"),
               dt.datetime(2020, 1, 1, tzinfo=zoneinfo.ZoneInfo("America/Chicago"), fold=1),
               dt.datetime(2020, 1, 1, tzinfo=V.PLUS3), dt.date(2020, 1, 1), dt.time(1, tzinfo=dt.UTC),
               dt.timedelta(1, 2, 3), uuid.UUID(int=5), [1, (2, 3)], {1: "a", "b": [2]}, {1, 2}, frozenset({"a"}),
               V.Color.red, V.Obj(a=1)]
    for s in samples:
        r = codec.dec(codec.enc(s))
        assert type(r) is type(s) and (r == s or repr(r) == repr(s)), (s, r)
    n = codec.dec(codec.enc(float("nan")))
    assert math.isnan(n)
