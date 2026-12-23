//! Native `Schema.dump` (reference: `Schema.dump`, `Schema._serialize`,
//! `Schema._invoke_dump_processors`, `Field.serialize`, `Field.get_value`,
//! `utils.get_value`, and every built-in `Field._serialize`).

use crate::engine::{get_plan, invoke_processors, resolve_nested};
use crate::gat;
use crate::globals::G;
use crate::leaf;
use crate::plan::*;
use crate::pyutil::*;
use crate::stats;
use pyo3::exceptions::{PyAttributeError, PyIndexError, PyKeyError, PyTypeError};
use pyo3::ffi;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyList, PyString, PyTuple};

/// `Schema.dump(obj, many=many)` for an eligible schema.
pub fn dump_impl<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    obj: &Bound<'py, PyAny>,
    many: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let _guard = RecursionGuard::enter(py)?;
    let many_obj = match many {
        Some(m) if !m.is_none() => PyBool::new(py, m.is_truthy()?).to_owned().into_any(),
        _ => schema.getattr(intern!(py, "many"))?,
    };
    let many_t = many_obj.is_truthy()?;
    // Every read below mirrors the reference's lazy reads: once user code (a hook, a custom
    // field, a callable default, a nested schema...) has mutated state the plan snapshotted,
    // `plan.stale()` turns true and the rest of the call reads that state live.
    let pre = plan.hook(py, H_PRE_DUMP)?;
    let processed = if pre.is_truthy()? {
        // `_invoke_dump_processors`: two `_invoke_processors` calls, each reading `_hooks[tag]`.
        let d = invoke_processors(
            py,
            g,
            schema,
            &pre,
            false,
            obj.clone(),
            &many_obj,
            obj,
            None,
        )?;
        let pre = plan.hook_now(py, schema, H_PRE_DUMP)?;
        invoke_processors(py, g, schema, &pre, true, d, &many_obj, obj, None)?
    } else {
        obj.clone()
    };
    let mut result = if plan.stale() {
        // `self._serialize(processed_obj, many=many)` with whatever the hooks changed.
        stats::inc(&stats::PY_FALLBACK);
        let kw = PyDict::new(py);
        kw.set_item(intern!(py, "many"), &many_obj)?;
        schema.call_method(intern!(py, "_serialize"), (&processed,), Some(&kw))?
    } else {
        serialize(py, g, schema, plan, &processed, many_t)?
    };
    let post = plan.hook_now(py, schema, H_POST_DUMP)?;
    if post.is_truthy()? {
        result = invoke_processors(py, g, schema, &post, false, result, &many_obj, obj, None)?;
        let post = plan.hook_now(py, schema, H_POST_DUMP)?;
        result = invoke_processors(py, g, schema, &post, true, result, &many_obj, obj, None)?;
    }
    Ok(result)
}

/// `Schema._serialize(obj, many=many)`.
fn serialize<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    obj: &Bound<'py, PyAny>,
    many: bool,
) -> PyResult<Bound<'py, PyAny>> {
    if many && !obj.is_none() {
        // `[self._serialize(d, many=False) for d in obj]`
        let out = PyList::empty(py);
        let one = |d: &Bound<'py, PyAny>| -> PyResult<()> {
            let v = if plan.stale() {
                py_serialize_one(py, schema, d)?
            } else {
                serialize_one(py, g, schema, plan, d)?
            };
            out.append(v)
        };
        if is_exact_list(obj) {
            let l = obj.cast::<PyList>().map_err(PyErr::from)?;
            let mut i = 0;
            while i < l.len() {
                one(&l.get_item(i)?)?;
                i += 1;
            }
        } else {
            for d in obj.try_iter()? {
                one(&d?)?;
            }
        }
        return Ok(out.into_any());
    }
    serialize_one(py, g, schema, plan, obj)
}

/// The reference method `self._serialize(d, many=False)` (used once the plan is stale).
fn py_serialize_one<'py>(
    py: Python<'py>,
    schema: &Bound<'py, PyAny>,
    d: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    stats::inc(&stats::PY_FALLBACK);
    let kw = PyDict::new(py);
    kw.set_item(intern!(py, "many"), false)?;
    schema.call_method(intern!(py, "_serialize"), (d,), Some(&kw))
}

fn serialize_one<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    obj: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let ret = match &plan.dict_class {
        None => PyDict::new(py).into_any(),
        Some(c) => {
            let r = call0(c.bind(py))?;
            if plan.stale() {
                // `self.dump_fields` is read after `self.dict_class()`.
                let d = schema.getattr(intern!(py, "dump_fields"))?;
                return serialize_resume(py, g, schema, plan, obj, r, &d, None, None, None);
            }
            r
        }
    };
    let missing = g.missing.bind(py);
    let exact = is_exact_dict(&ret);
    let mut lp = crate::loops::FieldLoop::start(py, plan.dump_fields_obj.bind(py))?;
    for (i, e) in plan.dump_fields.iter().enumerate() {
        lp.step(i)?;
        let v = field_serialize(py, g, plan, e, obj)?;
        if plan.stale() {
            let d = plan.dump_fields_obj.bind(py).clone();
            let it = lp.resume_iter();
            return serialize_resume(
                py,
                g,
                schema,
                plan,
                obj,
                ret,
                &d,
                Some(i + 1),
                Some((e, v)),
                it,
            );
        }
        if v.is(missing) {
            continue;
        }
        if exact {
            ret.cast::<PyDict>()
                .map_err(PyErr::from)?
                .set_item(e.out_key.bind(py), &v)?;
        } else {
            setitem(&ret, e.out_key.bind(py), &v)?;
        }
    }
    Ok(ret)
}

/// Iterator over `d.items()` positioned like the reference's `for ... in d.items()` loop after
/// `consumed` entries (None: a loop that has not started). Raises the reference's
/// `RuntimeError` if `d` (an exact dict) changed size since the loop started with
/// `expected_len` entries.
pub fn resume_items<'py>(
    py: Python<'py>,
    d: &Bound<'py, PyAny>,
    consumed: Option<usize>,
    expected_len: usize,
) -> PyResult<Bound<'py, pyo3::types::PyIterator>> {
    if let Some(n) = consumed {
        if is_exact_dict(d) && d.len()? != expected_len {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "dictionary changed size during iteration",
            ));
        }
        let mut it = d.call_method0(intern!(py, "items"))?.try_iter()?;
        for _ in 0..n {
            if it.next().transpose()?.is_none() {
                break;
            }
        }
        return Ok(it);
    }
    d.call_method0(intern!(py, "items"))?.try_iter()
}

/// The rest of `Schema._serialize`'s loop after the plan went stale, with the reference's exact
/// reads: `pending` is the field whose `serialize` just returned (its `data_key` is read now),
/// then the loop continues over the same mapping `d`, calling the fields' Python methods.
#[allow(clippy::too_many_arguments)]
fn serialize_resume<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    obj: &Bound<'py, PyAny>,
    ret: Bound<'py, PyAny>,
    d: &Bound<'py, PyAny>,
    consumed: Option<usize>,
    pending: Option<(&DumpEntry, Bound<'py, PyAny>)>,
    iter: Option<Bound<'py, pyo3::types::PyIterator>>,
) -> PyResult<Bound<'py, PyAny>> {
    stats::inc(&stats::PY_FALLBACK);
    let missing = g.missing.bind(py);
    let store = |attr_name: &Bound<'py, PyAny>,
                 field_obj: &Bound<'py, PyAny>,
                 value: &Bound<'py, PyAny>|
     -> PyResult<()> {
        if value.is(missing) {
            return Ok(());
        }
        let dk = field_obj.getattr(intern!(py, "data_key"))?;
        let key = if dk.is_none() { attr_name.clone() } else { dk };
        setitem(&ret, &key, value)
    };
    if let Some((e, v)) = pending {
        store(e.attr_name.bind(py), e.fp.field.bind(py), &v)?;
    }
    let iter = match iter {
        Some(it) => it,
        None => resume_items(py, d, consumed, plan.dump_fields.len())?,
    };
    for item in iter {
        let item = item?;
        let (attr_name, field_obj) = item.extract::<(Bound<'py, PyAny>, Bound<'py, PyAny>)>()?;
        let accessor = schema.getattr(intern!(py, "get_attribute"))?;
        let value = vcall(
            &field_obj.getattr(intern!(py, "serialize"))?,
            &[&attr_name, obj, &accessor],
            Some(g.kw_accessor.bind(py)),
        )?;
        store(&attr_name, &field_obj, &value)?;
    }
    Ok(ret)
}

/// `field_obj.serialize(attr_name, obj, accessor=self.get_attribute)`.
fn field_serialize<'py>(
    py: Python<'py>,
    g: &'static G,
    plan: &SchemaPlan,
    e: &DumpEntry,
    obj: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let fp = &*e.fp;
    match &fp.ser {
        Ser::Py(bound) => {
            stats::inc(&stats::CUSTOM_FIELD_CALLS);
            vcall(
                bound.bind(py),
                &[e.attr_name.bind(py), obj, plan.accessor.bind(py)],
                Some(g.kw_accessor.bind(py)),
            )
        }
        Ser::Native {
            check_attribute,
            dump_default,
            default_callable,
            ..
        } => {
            let value = if *check_attribute {
                let missing = g.missing.bind(py);
                let mut v = match &e.getter {
                    Getter::Native(path) => get_value(py, g, obj, path, missing)?,
                    Getter::Accessor { accessor, key } => {
                        vcall(accessor.bind(py), &[obj, key.bind(py), missing], None)?
                    }
                    Getter::PyGetValue { get_value } => {
                        stats::inc(&stats::CUSTOM_FIELD_CALLS);
                        vcall(
                            get_value.bind(py),
                            &[obj, e.attr_name.bind(py), plan.accessor.bind(py)],
                            Some(g.kw_accessor.bind(py)),
                        )?
                    }
                };
                if v.is(missing) {
                    let d = dump_default.bind(py);
                    v = if *default_callable {
                        call0(d)?
                    } else {
                        d.clone()
                    };
                }
                if v.is(missing) {
                    return Ok(v);
                }
                v
            } else {
                py.None().into_bound(py)
            };
            ser_value(py, g, fp, &value, e.attr_name.bind(py), obj)
        }
    }
}

/// `utils.get_value(obj, key, default)`.
pub fn get_value<'py>(
    py: Python<'py>,
    g: &G,
    obj: &Bound<'py, PyAny>,
    path: &KeyPath,
    default: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    match path {
        KeyPath::Single(k) => get_value_for_key(py, obj, k.bind(py), default),
        KeyPath::Dotted(parts) => {
            let mut o = obj.clone();
            for k in parts {
                o = get_value_for_key(py, &o, k.bind(py), default)?;
            }
            Ok(o)
        }
        KeyPath::Generic(k) => vcall(
            g.utils_get_value.bind(py),
            &[obj, k.bind(py), default],
            None,
        ),
    }
}

fn getattr_default<'py>(
    obj: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    default: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if is_str(key) {
        let k = key.cast::<PyString>().map_err(PyErr::from)?;
        return Ok(lookup_attr(obj, k)?.unwrap_or_else(|| default.clone()));
    }
    // getattr() with a non-str name raises TypeError
    match obj.getattr(key.cast::<PyString>().map_err(|_| {
        PyTypeError::new_err(format!(
            "attribute name must be string, not '{}'",
            key.get_type()
                .name()
                .map(|n| n.to_string())
                .unwrap_or_default()
        ))
    })?) {
        Ok(v) => Ok(v),
        Err(e) if e.is_instance_of::<PyAttributeError>(obj.py()) => Ok(default.clone()),
        Err(e) => Err(e),
    }
}

/// `utils._get_value_for_key(obj, key, default)`.
pub fn get_value_for_key<'py>(
    py: Python<'py>,
    obj: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
    default: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if is_exact_dict(obj) {
        let d = obj.cast::<PyDict>().map_err(PyErr::from)?;
        if let Some(v) = d.get_item(key)? {
            return Ok(v);
        }
        return getattr_default(obj, key, default);
    }
    // Plain objects (generic getattr, no subscript slots): `hasattr(obj, "__getitem__")` is
    // False or `obj[key]` would raise TypeError — both end in `getattr(obj, key, default)`.
    // SAFETY: `obj` is a live object (we hold a reference), so its type object and the slot
    // tables it points to are valid for reads while the GIL is held; we only read the slot
    // pointers and compare them, never call through them.
    unsafe {
        let tp = ffi::Py_TYPE(obj.as_ptr());
        // A false negative (distinct addresses for the same function) only selects the slow path.
        let generic = (*tp).tp_getattro.is_some_and(|f| {
            std::ptr::fn_addr_eq(f, ffi::PyObject_GenericGetAttr as ffi::getattrofunc)
        });
        let m = (*tp).tp_as_mapping;
        let s = (*tp).tp_as_sequence;
        let no_sub =
            (m.is_null() || (*m).mp_subscript.is_none()) && (s.is_null() || (*s).sq_item.is_none());
        if generic && no_sub {
            return getattr_default(obj, key, default);
        }
    }
    if !obj.hasattr(intern!(py, "__getitem__"))? {
        return getattr_default(obj, key, default);
    }
    match obj.get_item(key) {
        Ok(v) => Ok(v),
        Err(e)
            if e.is_instance_of::<PyKeyError>(py)
                || e.is_instance_of::<PyIndexError>(py)
                || e.is_instance_of::<PyTypeError>(py)
                || e.is_instance_of::<PyAttributeError>(py) =>
        {
            getattr_default(obj, key, default).map_err(|e2| chain_context(py, e2, &e))
        }
        Err(e) => Err(e),
    }
}

/// `utils.ensure_text_type(val)`.
pub fn ensure_text<'py>(py: Python<'py>, v: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if is_exact_str(v) {
        return Ok(v.clone());
    }
    if is_bytes(v) {
        let exact_bytes = v.get_type().is(py.get_type::<pyo3::types::PyBytes>());
        let fast = if exact_bytes {
            // Strict UTF-8 validity is identical in Rust and CPython (both reject surrogates,
            // overlongs, > U+10FFFF); invalid input goes to `bytes.decode` for the real error.
            std::str::from_utf8(
                v.cast::<pyo3::types::PyBytes>()
                    .map_err(PyErr::from)?
                    .as_bytes(),
            )
            .ok()
            .map(|t| PyString::new(py, t).into_any())
        } else {
            None
        };
        let s = if let Some(s) = fast {
            s
        } else {
            v.call_method1(intern!(py, "decode"), ("utf-8",))?
        };
        return py_str(&s);
    }
    py_str(v)
}

/// `Field._serialize(value, attr, obj)` dispatch.
pub fn ser_value<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    value: &Bound<'py, PyAny>,
    attr: &Bound<'py, PyAny>,
    obj: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    match &fp.ser_kind {
        SerKind::Raw => Ok(value.clone()),
        SerKind::Constant(c) => Ok(c.bind(py).clone()),
        SerKind::Method(m) => match m {
            Some(f) => call1(f.bind(py), obj),
            None => Ok(g.missing.bind(py).clone()),
        },
        SerKind::Function(f) => call1(f.bind(py), obj),
        SerKind::Py(b) => {
            stats::inc(&stats::CUSTOM_FIELD_CALLS);
            vcall(b.bind(py), &[value, attr, obj], None)
        }
        _ if value.is_none() => {
            // Every remaining built-in `_serialize` starts with `if value is None: return None`
            // except Nested/Pluck, which first resolve `self.schema`.
            match &fp.ser_kind {
                SerKind::Nested(n) | SerKind::Pluck { nested: n, .. } => {
                    resolve_nested(py, n)?;
                    Ok(value.clone())
                }
                _ => Ok(value.clone()),
            }
        }
        SerKind::String => ensure_text(py, value),
        SerKind::Uuid => leaf::uuid_to_str(py, g, value),
        SerKind::Number {
            format,
            to_string,
            as_string,
        } => {
            let ret = format_num(py, g, format, value)?;
            if *as_string {
                match to_string {
                    ToStr::Str => py_str(&ret),
                    ToStr::DecimalF => py.import("builtins")?.getattr("format")?.call1((ret, "f")),
                    ToStr::Py(b) => call1(b.bind(py), &ret),
                }
            } else {
                Ok(ret)
            }
        }
        SerKind::Temporal { f } => match f {
            TempSerFn::Call(func) => call1(func.bind(py), value),
            TempSerFn::Iso(which) => leaf::iso_format(py, g, value, *which),
            TempSerFn::Rfc => leaf::rfc_format(py, g, value),
            TempSerFn::Timestamp => leaf::timestamp(py, g, value, false),
            TempSerFn::TimestampMs => leaf::timestamp(py, g, value, true),
            TempSerFn::Strftime(fmt) => {
                value.call_method1(intern!(py, "strftime"), (fmt.bind(py),))
            }
        },
        SerKind::TimeDelta { unit, unit_i } => {
            leaf::timedelta_div(py, g, value, unit.bind(py), *unit_i)
        }
        SerKind::Ip { exploded } => leaf::ip_to_str(py, g, value, *exploded),
        SerKind::List(inner) => {
            // `[self.inner._serialize(each, attr, obj) for each in value]`: `self.inner` is read
            // per item, so once user code may have changed it the rest is read live.
            let out = PyList::empty(py);
            let mark = crate::watch::mutation_mark();
            let mut it = value.try_iter()?;
            while let Some(each) = it.next() {
                let each = each?;
                if crate::watch::mutation_mark() != mark {
                    let lf = fp.field.bind(py);
                    let mut each = Some(each);
                    loop {
                        let e = match each.take() {
                            Some(e) => e,
                            None => match it.next() {
                                Some(e) => e?,
                                None => break,
                            },
                        };
                        let inner_now = gat!(lf, "inner")?;
                        out.append(
                            inner_now.call_method1(intern!(py, "_serialize"), (e, attr, obj))?,
                        )?;
                    }
                    break;
                }
                out.append(ser_value(py, g, inner, &each, attr, obj)?)?;
            }
            Ok(out.into_any())
        }
        SerKind::Tuple { fields, list } => {
            // tuple(field._serialize(each, attr, obj) for field, each in zip(self.tuple_fields, value, strict=True))
            let kw = PyDict::new(py);
            kw.set_item(intern!(py, "strict"), true)?;
            let z = g
                .builtin_zip
                .bind(py)
                .call((list.bind(py), value), Some(&kw))?;
            let mut out = Vec::new();
            for (i, pair) in z.try_iter()?.enumerate() {
                let pair = pair?;
                let t = pair.cast::<PyTuple>().map_err(PyErr::from)?;
                let f = t.get_item(0)?;
                let each = t.get_item(1)?;
                match fields.get(i) {
                    Some(fpi) if fpi.field.as_ptr() == f.as_ptr() => {
                        out.push(ser_value(py, g, fpi, &each, attr, obj)?)
                    }
                    _ => out.push(f.call_method1(intern!(py, "_serialize"), (each, attr, obj))?),
                }
            }
            Ok(PyTuple::new(py, out)?.into_any())
        }
        SerKind::Mapping {
            mapping_type,
            key,
            value: vf,
            any_field,
        } => ser_mapping(py, g, fp, mapping_type, key, vf, *any_field, value),
        SerKind::Enum { by_value, inner } => {
            let val = if *by_value {
                value.getattr(intern!(py, "value"))?
            } else {
                value.getattr(intern!(py, "name"))?
            };
            ser_value(py, g, inner, &val, attr, obj)
        }
        SerKind::Nested(n) => {
            let schema = resolve_nested(py, n)?;
            nested_dump(py, g, &schema, value, n)
        }
        SerKind::Pluck {
            nested,
            field_name,
            many,
        } => {
            let schema = resolve_nested(py, nested)?;
            let ret = nested_dump(py, g, &schema, value, nested)?;
            if ret.is_none() {
                return Ok(ret);
            }
            let key = pluck_key(py, &schema, field_name.bind(py))?;
            if *many {
                let out = PyList::empty(py);
                for d in ret.try_iter()? {
                    out.append(d?.get_item(&key)?)?;
                }
                Ok(out.into_any())
            } else {
                ret.get_item(&key)
            }
        }
    }
}

/// `Pluck._field_data_key`.
pub fn pluck_key<'py>(
    py: Python<'py>,
    schema: &Bound<'py, PyAny>,
    field_name: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let f = schema
        .getattr(intern!(py, "fields"))?
        .get_item(field_name)?;
    let dk = f.getattr(intern!(py, "data_key"))?;
    Ok(if dk.is_none() { field_name.clone() } else { dk })
}

/// `schema.dump(nested_obj, many=schema.many or self.many)` for Nested.
fn nested_dump<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
    n: &NestedP,
) -> PyResult<Bound<'py, PyAny>> {
    let sm = schema.getattr(intern!(py, "many"))?;
    let many = if sm.is_truthy()? {
        sm
    } else {
        n.many.bind(py).clone()
    };
    let plan = get_plan(py, g, schema)?;
    let p = &plan.get().plan;
    if p.dump_entry_ok {
        stats::inc(&stats::NATIVE_NESTED);
        dump_impl(py, g, schema, p, value, Some(&many))
    } else {
        stats::inc(&stats::PY_FALLBACK);
        vcall(
            &schema.getattr(intern!(py, "dump"))?,
            &[value, &many],
            Some(g.kw_many.bind(py)),
        )
    }
}

pub fn format_num<'py>(
    py: Python<'py>,
    g: &G,
    f: &NumFormat,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    match f {
        NumFormat::Int => py_int(value),
        NumFormat::Float => py_float(value),
        NumFormat::Call(nt) => call1(nt.bind(py), value),
        NumFormat::Py(b) => call1(b.bind(py), value),
        NumFormat::Decimal {
            places,
            rounding,
            allow_nan,
        } => {
            let s = py_str(value)?;
            let mut num = call1(g.decimal_cls.bind(py), &s)?;
            if *allow_nan && num.call_method0(intern!(py, "is_nan"))?.is_truthy()? {
                return call1(g.decimal_cls.bind(py), PyString::intern(py, "NaN").as_any());
            }
            if let Some(p) = places {
                if num.call_method0(intern!(py, "is_finite"))?.is_truthy()? {
                    let kw = PyDict::new(py);
                    kw.set_item(intern!(py, "rounding"), rounding.bind(py))?;
                    num = num.call_method(intern!(py, "quantize"), (p.bind(py),), Some(&kw))?;
                }
            }
            Ok(num)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn ser_mapping<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    mapping_type: &Option<Obj>,
    key_field: &Option<std::sync::Arc<FieldPlan>>,
    value_field: &Option<std::sync::Arc<FieldPlan>>,
    any_field: bool,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let mt = match mapping_type {
        Some(m) => m.bind(py).clone(),
        None => py.get_type::<PyDict>().into_any(),
    };
    if !any_field {
        return call1(&mt, value);
    }
    // `Mapping._serialize` reads `self.key_field` / `self.value_field` per item and
    // `self.mapping_type` once; after user code may have changed them (mutation mark moved),
    // they are read live from the field.
    let field = fp.field.bind(py);
    let mark = crate::watch::mutation_mark();
    let moved = || crate::watch::mutation_mark() != mark;
    let none = py.None().into_bound(py);
    let keys = PyDict::new(py);
    match key_field {
        None => {
            for k in value.try_iter()? {
                let k = k?;
                keys.set_item(&k, &k)?;
            }
        }
        Some(kf) => {
            for k in value.try_iter()? {
                let k = k?;
                let sk = if moved() {
                    gat!(field, "key_field")?
                        .call_method1(intern!(py, "_serialize"), (&k, &none, &none))?
                } else {
                    ser_value(py, g, kf, &k, &none, &none)?
                };
                keys.set_item(&k, sk)?;
            }
        }
    }
    let result = if moved() {
        call0(&gat!(field, "mapping_type")?)?
    } else {
        call0(&mt)?
    };
    let items: Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)> = if is_exact_dict(value) {
        value
            .cast::<PyDict>()
            .map_err(PyErr::from)?
            .iter()
            .collect()
    } else {
        let mut v = Vec::new();
        for it in value.call_method0(intern!(py, "items"))?.try_iter()? {
            v.push(it?.extract()?);
        }
        v
    };
    let value_is_none = if moved() {
        gat!(field, "value_field")?.is_none()
    } else {
        value_field.is_none()
    };
    if value_is_none {
        for (k, v) in items {
            if let Some(sk) = keys.get_item(&k)? {
                setitem(&result, &sk, &v)?;
            }
        }
        return Ok(result);
    }
    for (k, v) in items {
        // `result[keys[k]] = <value>`: the right-hand side is evaluated first
        let sv = match value_field {
            Some(vf) if !moved() => ser_value(py, g, vf, &v, &none, &none)?,
            _ => gat!(field, "value_field")?
                .call_method1(intern!(py, "_serialize"), (&v, &none, &none))?,
        };
        let sk = keys.as_any().get_item(&k)?;
        setitem(&result, &sk, &sv)?;
    }
    Ok(result)
}
