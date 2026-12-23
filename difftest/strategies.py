"""Hypothesis strategies: adversarial values, random schema *specs* (JSON-able) and a
builder that turns a spec into identical Schema classes for either implementation."""

from __future__ import annotations

import datetime as dt
import decimal
import string
import uuid
import zoneinfo

from hypothesis import strategies as st

import values as V

# ------------------------------------------------------------------ values

TZS = st.sampled_from([None, None, dt.UTC, V.PLUS3, zoneinfo.ZoneInfo("America/Chicago"),
                       dt.timezone(dt.timedelta(hours=-5, minutes=-30), "X")])

scalars = st.one_of(
    st.none(),
    st.booleans(),
    st.integers(min_value=-(2**70), max_value=2**70),
    st.sampled_from([10**400, -(10**30), 2**63, 0]),
    st.floats(allow_nan=True, allow_infinity=True),
    st.text(max_size=12),
    st.text(alphabet=string.digits + ".-+eE_ ", max_size=8),
    st.sampled_from(["true", "False", "yes", "0", "1", "nan", "inf", "1e3", "", " ", "2020-02-29",
                     "2020-02-29T10:00:00", "2020-02-29T10:00:00+01:00", "10:30", "a@b.co", "http://x.org",
                     "127.0.0.1", "::1", str(V.U), "red", "L", "Sat, 29 Feb 2020 13:45:30 -0000", "1582934400"]),
    st.binary(max_size=8),
    st.decimals(allow_nan=True, allow_infinity=True, places=None),
    st.datetimes(min_value=dt.datetime(1, 1, 2), max_value=dt.datetime(9999, 12, 30), timezones=TZS),
    st.dates(),
    st.times(timezones=TZS),
    st.timedeltas(),
    st.uuids(),
    st.sampled_from(list(V.Color) + list(V.Shade) + list(V.Level)),
)

values = st.recursive(
    scalars,
    lambda children: st.one_of(
        st.lists(children, max_size=4),
        st.tuples(children, children),
        st.dictionaries(st.text(max_size=4), children, max_size=4),
        st.frozensets(st.integers(-3, 3) | st.text(max_size=2), max_size=3),
    ),
    max_leaves=8,
)

json_scalars = st.one_of(st.none(), st.booleans(), st.integers(-1000, 1000), st.floats(-1e6, 1e6),
                         st.text(max_size=6))

# ------------------------------------------------------------------ validator specs

VALIDATOR_SPECS = st.one_of(
    st.builds(lambda a, b: {"k": "Range", "min": a, "max": b}, st.none() | st.integers(-5, 5),
              st.none() | st.integers(0, 20)),
    st.builds(lambda a, b, c, d: {"k": "Range", "min": a, "max": b, "min_inclusive": c, "max_inclusive": d},
              st.integers(-5, 5), st.integers(5, 20), st.booleans(), st.booleans()),
    st.builds(lambda a, b: {"k": "Length", "min": a, "max": b}, st.none() | st.integers(0, 3),
              st.none() | st.integers(2, 6)),
    st.builds(lambda e: {"k": "Length", "equal": e}, st.integers(0, 4)),
    st.builds(lambda c: {"k": "OneOf", "choices": c}, st.lists(json_scalars, max_size=4)),
    st.builds(lambda c: {"k": "NoneOf", "choices": c}, st.lists(json_scalars, max_size=4)),
    st.builds(lambda c: {"k": "Equal", "value": c}, json_scalars),
    st.sampled_from([{"k": "Regexp", "regex": r"^[a-z]+$"}, {"k": "Regexp", "regex": r"\d"},
                     {"k": "Email"}, {"k": "URL"}, {"k": "URL", "relative": True}, {"k": "false"},
                     {"k": "raise_dict"}, {"k": "raise_kwargs"}, {"k": "Predicate", "method": "isdigit"},
                     {"k": "ContainsOnly", "choices": [1, 2, "a"]}, {"k": "ContainsNoneOf", "choices": [1, "a"]}]),
    st.builds(lambda e: {"k": "Range", "min": 0, "error": e}, st.sampled_from(["{input} < {min}", "E", "{max}"])),
)


def build_validator(m, v):
    k = v["k"]
    if k == "Range":
        kw = {x: v[x] for x in ("min", "max", "min_inclusive", "max_inclusive", "error") if x in v}
        return m.validate.Range(**kw)
    if k == "Length":
        kw = {x: v[x] for x in ("min", "max", "equal") if x in v}
        return m.validate.Length(**kw)
    if k == "OneOf":
        return m.validate.OneOf(v["choices"])
    if k == "NoneOf":
        return m.validate.NoneOf(v["choices"])
    if k == "ContainsOnly":
        return m.validate.ContainsOnly(v["choices"])
    if k == "ContainsNoneOf":
        return m.validate.ContainsNoneOf(v["choices"])
    if k == "Equal":
        return m.validate.Equal(v["value"])
    if k == "Regexp":
        return m.validate.Regexp(v["regex"])
    if k == "Email":
        return m.validate.Email()
    if k == "URL":
        return m.validate.URL(relative=v.get("relative", False))
    if k == "Predicate":
        return m.validate.Predicate(v["method"])
    if k == "false":
        return lambda value: False
    if k == "raise_dict":
        def rd(value):
            if value in (None, 0, "", False):
                raise m.ValidationError({"sub": ["falsy"]})
        return rd
    if k == "raise_kwargs":
        def rk(value):
            if isinstance(value, str) and len(value) > 3:
                raise m.ValidationError(["too", "long"], hint=len(value))
        return rk
    raise ValueError(k)


# ------------------------------------------------------------------ field specs

SCALAR_KINDS = ["Raw", "String", "Integer", "Float", "Decimal", "Boolean", "DateTime", "NaiveDateTime",
                "AwareDateTime", "Date", "Time", "TimeDelta", "UUID", "Email", "Url", "IP", "IPv4", "IPv6",
                "IPInterface", "Enum", "Constant", "Function"]


@st.composite
def kind_options(draw, kind):
    o = {}
    if kind == "Integer":
        o["strict"] = draw(st.booleans())
        o["as_string"] = draw(st.booleans())
    elif kind == "Float":
        o["allow_nan"] = draw(st.booleans())
        o["as_string"] = draw(st.booleans())
    elif kind == "Decimal":
        o["places"] = draw(st.none() | st.integers(0, 4))
        o["rounding"] = draw(st.sampled_from([None, decimal.ROUND_UP, decimal.ROUND_HALF_EVEN, decimal.ROUND_FLOOR]))
        o["allow_nan"] = draw(st.booleans())
        o["as_string"] = draw(st.booleans())
    elif kind == "Boolean":
        if draw(st.booleans()):
            o["truthy"] = draw(st.lists(json_scalars, max_size=3))
            o["falsy"] = draw(st.lists(json_scalars, max_size=3))
    elif kind in ("DateTime", "NaiveDateTime", "AwareDateTime"):
        o["format"] = draw(st.sampled_from([None, "iso", "rfc", "timestamp", "timestamp_ms", "%Y-%m-%d %H:%M"]))
        if kind == "NaiveDateTime" and draw(st.booleans()):
            o["timezone"] = "UTC"
        if kind == "AwareDateTime" and draw(st.booleans()):
            o["default_timezone"] = draw(st.sampled_from(["UTC", "America/Chicago"]))
    elif kind == "Date":
        o["format"] = draw(st.sampled_from([None, "iso", "%d/%m/%Y"]))
    elif kind == "Time":
        o["format"] = draw(st.sampled_from([None, "iso", "%H:%M"]))
    elif kind == "TimeDelta":
        o["precision"] = draw(st.sampled_from(["weeks", "days", "hours", "minutes", "seconds", "milliseconds",
                                                "microseconds"]))
    elif kind == "Url":
        o["relative"] = draw(st.booleans())
        o["require_tld"] = draw(st.booleans())
    elif kind in ("IP", "IPv4", "IPv6", "IPInterface"):
        o["exploded"] = draw(st.booleans())
    elif kind == "Enum":
        o["enum"] = draw(st.sampled_from(["Color", "Shade", "Level", "Nullish"]))
        o["by_value"] = draw(st.sampled_from([False, True, "Integer", "String"]))
    elif kind == "Constant":
        o["constant"] = draw(json_scalars)
    elif kind == "Function":
        o["fn"] = draw(st.sampled_from(["get_a", "type_name", "none", "raise_key"]))
        o["deser"] = draw(st.sampled_from([None, "wrap", "raise_ve"]))
    return o


@st.composite
def common_options(draw, allow_required=True):
    o = {}
    if allow_required and draw(st.booleans()):
        o["required"] = True
    elif draw(st.integers(0, 4)) == 0:
        o["load_default"] = draw(json_scalars)
    if draw(st.integers(0, 3)) == 0:
        o["allow_none"] = draw(st.booleans())
    if draw(st.integers(0, 4)) == 0:
        o["dump_default"] = draw(json_scalars)
    if draw(st.integers(0, 3)) == 0:
        o["data_key"] = draw(st.sampled_from(["DK", "data-key", "", "Ü", "k.k"]))
    if draw(st.integers(0, 5)) == 0:
        o["attribute"] = draw(st.sampled_from(["attr", "a.b", "deep.x.y"]))
    if draw(st.integers(0, 6)) == 0:
        o["load_only"] = True
    elif draw(st.integers(0, 6)) == 0:
        o["dump_only"] = True
    if draw(st.integers(0, 2)) == 0:
        o["validate"] = draw(st.lists(VALIDATOR_SPECS, min_size=1, max_size=3))
    if draw(st.integers(0, 6)) == 0:
        o["error_messages"] = {"required": "REQ!", "null": "NULL {input}", "invalid": "INV"}
    if draw(st.integers(0, 6)) == 0:
        o["pre_load"] = draw(st.sampled_from(["identity", "strip_if_str"]))
    if draw(st.integers(0, 6)) == 0:
        o["post_load"] = draw(st.sampled_from(["identity", "wrap_list"]))
    return o


def field_spec(depth=0):
    @st.composite
    def _f(draw):
        choices = SCALAR_KINDS + (["List", "Tuple", "Dict", "Nested", "Pluck"] if depth < 2 else [])
        kind = draw(st.sampled_from(choices))
        spec = {"kind": kind, "opts": draw(kind_options(kind)), "common": draw(common_options())}
        if kind == "List":
            spec["inner"] = draw(field_spec(depth + 1))
        elif kind == "Tuple":
            spec["inners"] = draw(st.lists(field_spec(depth + 1), min_size=1, max_size=3))
        elif kind == "Dict":
            spec["keys"] = draw(st.none() | st.just({"kind": "String", "opts": {}, "common": {}}) |
                                st.just({"kind": "Integer", "opts": {}, "common": {}}))
            spec["values"] = draw(st.none() | field_spec(depth + 1))
        elif kind in ("Nested", "Pluck"):
            spec["schema"] = draw(schema_spec(depth + 1))
            spec["many"] = draw(st.booleans())
            spec["unknown"] = draw(st.sampled_from([None, "exclude", "include", "raise"]))
            if kind == "Nested" and draw(st.integers(0, 3)) == 0:
                names = [f["name"] for f in spec["schema"]["fields"]]
                spec["only"] = draw(st.lists(st.sampled_from(names), unique=True, max_size=len(names))) if names else []
        for k in ("inner", "inners", "values"):
            # inner fields of containers: required/load_default make no sense
            if isinstance(spec.get(k), dict):
                _strip_container_child(spec[k])
            elif isinstance(spec.get(k), list):
                for x in spec[k]:
                    _strip_container_child(x)
        return spec

    return _f()


def _strip_container_child(f):
    for k in ("data_key", "attribute", "load_only", "dump_only", "load_default", "dump_default"):
        f["common"].pop(k, None)


HOOK_SPECS = st.lists(
    st.fixed_dictionaries(
        {
            "tag": st.sampled_from(["pre_load", "post_load", "pre_dump", "post_dump", "validates_schema"]),
            "name": st.sampled_from(["h_a", "h_b", "h_c", "z_hook"]),
            "pass_collection": st.booleans(),
            "pass_original": st.booleans(),
            "skip_on_field_errors": st.booleans(),
            "action": st.sampled_from(["identity", "add_key", "raise", "raise_field", "drop_key"]),
        }
    ),
    max_size=3,
    unique_by=lambda h: h["name"],
)


def schema_spec(depth=0):
    @st.composite
    def _s(draw):
        n = draw(st.integers(0 if depth else 1, 5 if depth == 0 else 3))
        fields = []
        for i in range(n):
            f = draw(field_spec(depth))
            f["name"] = f"f{i}"
            fields.append(f)
        meta = {}
        if draw(st.integers(0, 3)) == 0:
            meta["unknown"] = draw(st.sampled_from(["exclude", "include", "raise"]))
        if draw(st.integers(0, 4)) == 0:
            meta["index_errors"] = False
        if draw(st.integers(0, 5)) == 0:
            meta["datetimeformat"] = draw(st.sampled_from(["rfc", "timestamp", "%Y"]))
        if draw(st.integers(0, 5)) == 0:
            meta["dateformat"] = "%Y/%m/%d"
        validates = []
        if fields and draw(st.integers(0, 3)) == 0:
            validates = draw(st.lists(st.sampled_from([f["name"] for f in fields]), max_size=2, unique=True))
        return {
            "fields": _dedupe_keys(fields),
            "meta": meta,
            "hooks": draw(HOOK_SPECS) if depth < 2 else [],
            "validates": validates,
            "ordered_dict": draw(st.integers(0, 6)) == 0,
        }

    return _s()


def _dedupe_keys(fields):
    """Avoid data_key/attribute collisions (those are constructor errors, covered
    elsewhere) so random schemas are usable."""
    seen_dk, seen_attr = set(), set()
    for f in fields:
        c = f["common"]
        dk = c.get("data_key", f["name"])
        if dk in seen_dk or any(dk == g["name"] for g in fields if g is not f and "data_key" not in g["common"]):
            c.pop("data_key", None)
            dk = f["name"]
        seen_dk.add(dk)
        at = c.get("attribute", f["name"])
        if at in seen_attr or at.split(".")[0] in seen_attr or any(
            at.split(".")[0] == g["name"] for g in fields if g is not f
        ):
            c.pop("attribute", None)
            at = f["name"]
        seen_attr.add(at)
        seen_attr.add(at.split(".")[0])
    return fields


CTOR_SPECS = st.fixed_dictionaries(
    {
        "many": st.sampled_from([None, None, True, False]),
        "partial": st.sampled_from([None, None, True, False, ["f0"], ["f1.f0", "f0"], ["f2"]]),
        "unknown": st.sampled_from([None, None, "exclude", "include", "raise"]),
        "only": st.sampled_from([None, None, None, ["f0"], ["f0", "f1"]]),
        "exclude": st.sampled_from([[], [], ["f1"], ["f0.f0"]]),
        "load_only": st.sampled_from([[], [], ["f0"]]),
        "dump_only": st.sampled_from([[], [], ["f1"]]),
    }
)

# ------------------------------------------------------------------ builder


_FUNCS = {
    "get_a": lambda obj: obj.get("a") if isinstance(obj, dict) else getattr(obj, "a", None),
    "type_name": lambda obj: type(obj).__name__,
    "none": lambda obj: None,
}


def _tz(name):
    return dt.UTC if name == "UTC" else zoneinfo.ZoneInfo(name)


def build_field(m, f, counter):  # noqa: PLR0912, C901
    kind = f["kind"]
    o = dict(f["opts"])
    c = dict(f["common"])
    kw = {}
    for k in ("required", "load_default", "allow_none", "dump_default", "data_key", "attribute",
              "load_only", "dump_only", "error_messages"):
        if k in c:
            kw[k] = c[k]
    if "validate" in c:
        kw["validate"] = [build_validator(m, v) for v in c["validate"]]
    if c.get("pre_load") == "identity":
        kw["pre_load"] = lambda v: v
    elif c.get("pre_load") == "strip_if_str":
        kw["pre_load"] = lambda v: v.strip() if isinstance(v, str) else v
    if c.get("post_load") == "identity":
        kw["post_load"] = [lambda v: v]
    elif c.get("post_load") == "wrap_list":
        kw["post_load"] = lambda v: [v]
    F = m.fields
    if kind in ("Raw", "String", "Boolean", "Date", "Time", "TimeDelta", "UUID", "Email", "Url", "IP", "IPv4",
                "IPv6", "IPInterface", "Integer", "Float", "Decimal", "DateTime"):
        args = []
        if kind == "Decimal":
            args = [o.pop("places"), o.pop("rounding")]
        if kind in ("Date", "Time", "DateTime") and "format" in o:
            args = [o.pop("format")]
        if kind == "TimeDelta":
            args = [o.pop("precision")]
        return getattr(F, kind)(*args, **o, **kw)
    if kind == "NaiveDateTime":
        tz = o.pop("timezone", None)
        return F.NaiveDateTime(o.get("format"), timezone=_tz(tz) if tz else None, **kw)
    if kind == "AwareDateTime":
        tz = o.pop("default_timezone", None)
        return F.AwareDateTime(o.get("format"), default_timezone=_tz(tz) if tz else None, **kw)
    if kind == "Enum":
        enum_cls = getattr(V, o["enum"])
        bv = o["by_value"]
        bv = getattr(F, bv) if isinstance(bv, str) else bv
        return F.Enum(enum_cls, by_value=bv, **kw)
    if kind == "Constant":
        kw.pop("required", None) if "load_default" in kw else None
        return F.Constant(o["constant"], **kw)
    if kind == "Function":
        ser = _FUNCS.get(o["fn"])
        if o["fn"] == "raise_key":
            ser = lambda obj: obj["__nope__"]  # noqa: E731
        deser = None
        if o["deser"] == "wrap":
            deser = lambda v: ("D", v)  # noqa: E731
        elif o["deser"] == "raise_ve":
            def deser(v):
                raise m.ValidationError("fn deser failed")
        return F.Function(ser, deser, **kw)
    if kind == "List":
        return F.List(build_field(m, f["inner"], counter), **kw)
    if kind == "Tuple":
        return F.Tuple([build_field(m, x, counter) for x in f["inners"]], **kw)
    if kind == "Dict":
        return F.Dict(
            keys=build_field(m, f["keys"], counter) if f["keys"] else None,
            values=build_field(m, f["values"], counter) if f["values"] else None,
            **kw,
        )
    if kind == "Nested":
        sub = build_schema(m, f["schema"], counter)
        return F.Nested(sub, many=f["many"], unknown=f["unknown"], only=f.get("only"), **kw)
    if kind == "Pluck":
        sub = build_schema(m, f["schema"], counter)
        names = [x["name"] for x in f["schema"]["fields"]]
        if not names:
            return F.Nested(sub, many=f["many"], **kw)
        return F.Pluck(sub, names[0], many=f["many"], unknown=f["unknown"], **kw)
    raise ValueError(kind)


def _hook_fn(m, h):
    action = h["action"]
    tag = h["tag"]
    name = h["name"]

    def act(data):
        if action == "raise":
            raise m.ValidationError(f"{name} failed")
        if action == "raise_field":
            raise m.ValidationError({"f0": [f"{name} field err"]}) if tag != "validates_schema" else \
                m.ValidationError(f"{name} on f0", "f0")
        if action == "add_key" and isinstance(data, dict):
            data = dict(data)
            data[f"added_{name}"] = 1
        if action == "drop_key" and isinstance(data, dict):
            data = dict(data)
            data.pop("f0", None)
        return data

    if tag == "validates_schema":
        if h["pass_original"]:
            def fn(self, data, original, **kw):
                m.rec(name, tag, sorted(kw))
                act(data)
        else:
            def fn(self, data, **kw):
                m.rec(name, tag, sorted(kw))
                act(data)
        return m.validates_schema(pass_collection=h["pass_collection"], pass_original=h["pass_original"],
                                  skip_on_field_errors=h["skip_on_field_errors"])(fn)
    if h["pass_original"] and tag in ("post_load", "post_dump"):
        def fn(self, data, original, **kw):
            m.rec(name, tag, sorted(kw))
            return act(data)
        return getattr(m, tag)(pass_collection=h["pass_collection"], pass_original=True)(fn)

    def fn(self, data, **kw):
        m.rec(name, tag, sorted(kw))
        return act(data)

    return getattr(m, tag)(pass_collection=h["pass_collection"])(fn)


def build_schema(m, spec, counter=None):
    counter = counter if counter is not None else [0]
    counter[0] += 1
    attrs = {f["name"]: build_field(m, f, counter) for f in spec["fields"]}
    meta = dict(spec["meta"])
    meta["register"] = False
    attrs["Meta"] = type("Meta", (), meta)
    for h in spec.get("hooks", []):
        attrs[h["name"]] = _hook_fn(m, h)
    for i, fname in enumerate(spec.get("validates", [])):
        def v(self, value, data_key, _fname=fname, **kw):
            m.rec("validates", _fname, data_key)
            if value in (None, "", 0):
                raise m.ValidationError(f"validates {_fname}")
        attrs[f"validate_{i}"] = m.validates(fname)(v)
    if spec.get("ordered_dict"):
        import collections

        attrs["dict_class"] = collections.OrderedDict
    return type(f"Gen{counter[0]}", (m.Schema,), attrs)


# ------------------------------------------------------------------ data for a spec

KIND_VALUES = {
    "String": st.text(max_size=6),
    "Integer": st.integers(-100, 100) | st.text(alphabet="0123456789-", min_size=1, max_size=4),
    "Float": st.floats(allow_nan=True) | st.integers(-5, 5),
    "Decimal": st.decimals(allow_nan=False, places=3, min_value=-1000, max_value=1000).map(str),
    "Boolean": st.sampled_from([True, False, "true", "0", "yes", 1]),
    "DateTime": st.sampled_from(["2020-02-29T10:00:00", "2020-02-29T10:00:00+05:30", "Sat, 29 Feb 2020 13:45:30 -0000",
                                 1582934400, "1582934400.5", "2020-02-29 10:00", "2020"]),
    "Date": st.sampled_from(["2020-02-29", "29/02/2020", "2020/02/29"]),
    "Time": st.sampled_from(["10:30:00", "10:30", "25:00"]),
    "TimeDelta": st.integers(-1000, 1000) | st.floats(-1e6, 1e6),
    "UUID": st.uuids().map(str),
    "Email": st.sampled_from(["a@b.co", "bad", "x@localhost"]),
    "Url": st.sampled_from(["http://x.org", "/rel", "ftp://localhost/x", "nope"]),
    "IP": st.sampled_from(["127.0.0.1", "::1", "x"]),
    "IPv4": st.sampled_from(["127.0.0.1", "::1"]),
    "IPv6": st.sampled_from(["127.0.0.1", "::1"]),
    "IPInterface": st.sampled_from(["10.0.0.1/8", "::1/128", "1.2.3.4/33"]),
    "Enum": st.sampled_from(["red", 1, "L", "D", None, "something", 2]),
}


def value_for(spec, *, load=True):
    """Strategy producing a (mostly) plausible value for a field spec, mixed with
    adversarial values."""
    kind = spec["kind"]
    adversarial = values
    if kind in KIND_VALUES:
        base = KIND_VALUES[kind]
        if not load and kind in ("DateTime", "Date", "Time", "TimeDelta", "UUID", "Decimal", "IP", "IPv4", "IPv6",
                                 "IPInterface", "Enum"):
            base = {
                "DateTime": st.datetimes(timezones=TZS),
                "Date": st.dates(),
                "Time": st.times(),
                "TimeDelta": st.timedeltas(),
                "UUID": st.uuids(),
                "Decimal": st.decimals(allow_nan=True, places=2),
                "IP": st.sampled_from([V.U]) | st.ip_addresses(),
                "IPv4": st.ip_addresses(v=4),
                "IPv6": st.ip_addresses(v=6),
                "IPInterface": st.just(__import__("ipaddress").ip_interface("10.0.0.1/8")),
                "Enum": st.sampled_from(list(V.Color) + list(V.Shade) + list(V.Nullish)),
            }[kind]
        return st.one_of(base, base, adversarial)
    if kind == "List":
        return st.one_of(st.lists(value_for(spec["inner"], load=load), max_size=3), adversarial)
    if kind == "Tuple":
        return st.one_of(st.tuples(*[value_for(x, load=load) for x in spec["inners"]]).map(
            lambda t: list(t) if load else t), adversarial)
    if kind == "Dict":
        vs = value_for(spec["values"], load=load) if spec["values"] else values
        return st.one_of(st.dictionaries(st.sampled_from(["a", "b", "1", "x"]), vs, max_size=3), adversarial)
    if kind == "Nested":
        one = data_for(spec["schema"], load=load)
        return st.one_of(st.lists(one, max_size=3) if spec["many"] else one, adversarial, st.none())
    if kind == "Pluck":
        names = spec["schema"]["fields"]
        inner = value_for(names[0], load=load) if names else values
        return st.one_of(st.lists(inner, max_size=3) if spec["many"] else inner, adversarial)
    return adversarial


def data_for(spec, *, load=True):
    @st.composite
    def _d(draw):
        out = {}
        for f in spec["fields"]:
            c = f["common"]
            key = c.get("data_key", f["name"]) if load else f["name"]
            choice = draw(st.integers(0, 9))
            if choice == 0:
                continue  # missing
            if choice == 1:
                out[key] = None
                continue
            val = draw(value_for(f, load=load))
            if not load and "attribute" in c:
                # place value under the attribute path
                parts = c["attribute"].split(".")
                cur = out
                for p in parts[:-1]:
                    cur = cur.setdefault(p, {}) if isinstance(cur.get(p, {}), dict) else {}
                cur[parts[-1]] = val
            else:
                out[key] = val
        if draw(st.integers(0, 3)) == 0:
            for k in draw(st.lists(st.sampled_from(["zz", "unknown1", "f9", "DK"]), max_size=3, unique=True)):
                out.setdefault(k, draw(json_scalars))
        return out

    return _d()
