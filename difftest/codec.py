"""Lossless tagged-JSON codec for regression cases (values that JSON cannot carry
natively: floats incl. nan/-0.0, huge ints, bytes, Decimal, datetimes with tz, tuples,
sets, dicts with non-str keys, enums, attribute objects)."""

from __future__ import annotations

import datetime as dt
import decimal
import enum
import hashlib
import json
import uuid
import zoneinfo
from pathlib import Path

import values as V

REGRESSIONS = Path(__file__).resolve().parent / "regressions"


def _tz_enc(tz):
    if tz is None:
        return None
    if tz is dt.UTC:
        return {"utc": True}
    if isinstance(tz, zoneinfo.ZoneInfo):
        return {"zone": tz.key}
    if isinstance(tz, dt.timezone):
        off = tz.utcoffset(None)
        return {"offset": [off.days, off.seconds, off.microseconds], "name": tz.tzname(None)}
    raise TypeError(f"cannot encode tzinfo {tz!r}")


def _tz_dec(o):
    if o is None:
        return None
    if o.get("utc"):
        return dt.UTC
    if "zone" in o:
        return zoneinfo.ZoneInfo(o["zone"])
    return dt.timezone(dt.timedelta(*o["offset"]), o["name"])


def enc(v):  # noqa: PLR0911, C901
    if v is None or v is True or v is False:
        return v
    tp = type(v)
    if tp is int:
        return v if abs(v) < 2**53 else {"$int": str(v)}
    if tp is float:
        return {"$float": float.hex(v) if v == v else ("nan" if str(v)[0] != "-" else "-nan")}
    if tp is str:
        return v if not v.startswith("$") else {"$str": v}
    if tp is bytes:
        return {"$bytes": v.hex()}
    if isinstance(v, enum.Enum):
        return {"$enum": f"{type(v).__name__}.{v.name}"}
    if isinstance(v, decimal.Decimal):
        return {"$dec": str(v)}
    if isinstance(v, dt.datetime):
        return {"$dt": v.replace(tzinfo=None).isoformat(), "tz": _tz_enc(v.tzinfo), "fold": v.fold}
    if isinstance(v, dt.date):
        return {"$date": v.isoformat()}
    if isinstance(v, dt.time):
        return {"$time": v.replace(tzinfo=None).isoformat(), "tz": _tz_enc(v.tzinfo), "fold": v.fold}
    if isinstance(v, dt.timedelta):
        return {"$td": [v.days, v.seconds, v.microseconds]}
    if isinstance(v, uuid.UUID):
        return {"$uuid": str(v)}
    if tp is list:
        return [enc(x) for x in v]
    if tp is tuple:
        return {"$tuple": [enc(x) for x in v]}
    if tp in (set, frozenset):
        return {"$set": [enc(x) for x in v], "frozen": tp is frozenset}
    if tp is dict:
        return {"$dict": [[enc(k), enc(x)] for k, x in v.items()]}
    if isinstance(v, V.Obj):
        return {"$obj": [[k, enc(x)] for k, x in v.__dict__.items()]}
    raise TypeError(f"cannot encode {tp.__name__}: {v!r}")


def dec(o):  # noqa: PLR0911, C901
    if isinstance(o, list):
        return [dec(x) for x in o]
    if not isinstance(o, dict):
        return o
    if "$int" in o:
        return int(o["$int"])
    if "$float" in o:
        f = o["$float"]
        return float("nan") if f == "nan" else (-float("nan") if f == "-nan" else float.fromhex(f))
    if "$str" in o:
        return o["$str"]
    if "$bytes" in o:
        return bytes.fromhex(o["$bytes"])
    if "$enum" in o:
        cls, name = o["$enum"].split(".")
        return getattr(V, cls)[name]
    if "$dec" in o:
        return decimal.Decimal(o["$dec"])
    if "$dt" in o:
        return dt.datetime.fromisoformat(o["$dt"]).replace(tzinfo=_tz_dec(o["tz"]), fold=o.get("fold", 0))
    if "$date" in o:
        return dt.date.fromisoformat(o["$date"])
    if "$time" in o:
        return dt.time.fromisoformat(o["$time"]).replace(tzinfo=_tz_dec(o["tz"]), fold=o.get("fold", 0))
    if "$td" in o:
        return dt.timedelta(*o["$td"])
    if "$uuid" in o:
        return uuid.UUID(o["$uuid"])
    if "$tuple" in o:
        return tuple(dec(x) for x in o["$tuple"])
    if "$set" in o:
        items = [dec(x) for x in o["$set"]]
        return frozenset(items) if o.get("frozen") else set(items)
    if "$dict" in o:
        return {_hashable(dec(k)): dec(x) for k, x in o["$dict"]}
    if "$obj" in o:
        return V.Obj(**{k: dec(x) for k, x in o["$obj"]})
    return {k: dec(x) for k, x in o.items()}


def _hashable(k):
    return tuple(k) if isinstance(k, list) else k


def save_regression(kind: str, case: dict, report: str) -> Path:
    """Persist a minimised failing case.  ``kind`` selects the replayer."""
    REGRESSIONS.mkdir(exist_ok=True)
    body = {"kind": kind, "case": enc(case)}
    text = json.dumps(body, sort_keys=True)
    h = hashlib.sha256(text.encode()).hexdigest()[:12]
    path = REGRESSIONS / f"{kind}-{h}.json"
    body["first_report"] = report[:4000]
    path.write_text(json.dumps(body, indent=1, sort_keys=True) + "\n")
    return path


def load_regressions():
    if not REGRESSIONS.exists():
        return []
    out = []
    for p in sorted(REGRESSIONS.glob("*.json")):
        body = json.loads(p.read_text())
        out.append((p.name, body["kind"], dec(body["case"])))
    return out
