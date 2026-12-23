//! Native `Schema.load` / `Schema.validate` (reference: `Schema._do_load`,
//! `Schema._deserialize`, `Schema._call_and_store`, `Schema._invoke_*`, `Schema._run_validator`,
//! `Field.deserialize`, `Field._validate_missing`, `Field.make_error`, and every built-in
//! `Field._deserialize`).

use crate::engine::{get_plan, invoke_processors, resolve_nested};
use crate::fail::*;
use crate::gat;
use crate::globals::G;
use crate::leaf;
use crate::plan::*;
use crate::pyutil::*;
use crate::ser::{ensure_text, format_num, pluck_key};
use crate::stats;
use crate::validators;
use pyo3::exceptions::{
    PyAssertionError, PyAttributeError, PyKeyError, PyOverflowError, PyTypeError,
    PyUnboundLocalError, PyValueError,
};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyList, PySet, PyString, PyTuple};

/// The `partial` keyword argument forwarded to `Field.deserialize` (absent or a value).
#[derive(Clone, Copy)]
pub enum PArg<'a, 'py> {
    Absent,
    Val(&'a Bound<'py, PyAny>),
}

// ===================================================================== make_error

/// `field.make_error(key, **kwargs)` → the raised failure.
fn make_error<'py>(
    py: Python<'py>,
    _g: &G,
    fp: &FieldPlan,
    key: &str,
    kwargs: &[(&str, &Bound<'py, PyAny>)],
) -> Fail {
    let r = (|| -> PyResult<Fail> {
        if let Some(me) = &fp.make_error {
            let kw = PyDict::new(py);
            for (k, v) in kwargs {
                kw.set_item(*k, *v)?;
            }
            let exc = me.bind(py).call((key,), Some(&kw))?;
            return Ok(Fail::Py(err_from_raised_object(py, exc)));
        }
        let em = fp.error_messages.bind(py);
        let k = PyString::new(py, key);
        let msg = match em.get_item(&k) {
            Ok(m) => m,
            Err(e) if e.is_instance_of::<PyKeyError>(py) => {
                let class_name = fp.field.bind(py).get_type().name()?.to_string();
                let message = format!(
                    "ValidationError raised by `{class_name}`, but error key `{key}` does not exist in the `error_messages` dictionary."
                );
                return Ok(Fail::Py(raise_from(
                    py,
                    PyAssertionError::new_err(message),
                    e,
                )));
            }
            Err(e) => return Err(e),
        };
        let msg = if is_str(&msg) || is_bytes(&msg) {
            let skip = is_exact_str(&msg) && {
                let s = msg.cast::<PyString>().map_err(PyErr::from)?;
                matches!(s.to_str(), Ok(t) if !t.contains('{') && !t.contains('}'))
            };
            if skip {
                msg
            } else {
                let kw = PyDict::new(py);
                for (k, v) in kwargs {
                    kw.set_item(*k, *v)?;
                }
                msg.getattr(intern!(py, "format"))?.call((), Some(&kw))?
            }
        } else {
            msg
        };
        Ok(Fail::Invalid(Invalid::msg(py, msg)?))
    })();
    match r {
        Ok(f) => f,
        Err(e) => Fail::Py(e),
    }
}

/// `raise self.make_error(key, **kwargs) from error` inside `except ... as error:`: if
/// `make_error` itself raises (bad message template, overridden `make_error`, ...), that
/// exception is implicitly chained to `error` as in the reference. `handled` produces the
/// handled exception (lazily: native fast paths only build it when it is observable).
fn make_error_from<'py>(
    py: Python<'py>,
    g: &G,
    fp: &FieldPlan,
    key: &str,
    kwargs: &[(&str, &Bound<'py, PyAny>)],
    handled: impl FnOnce() -> Option<PyErr>,
) -> Fail {
    match make_error(py, g, fp, key, kwargs) {
        Fail::Py(err) => match handled() {
            Some(h) => Fail::Py(chain_at_end(py, err, &h)),
            None => Fail::Py(err),
        },
        f => f,
    }
}

// ===================================================================== utils

/// `utils.is_iterable_but_not_string(obj) and not isinstance(obj, Mapping)`.
pub fn is_collection<'py>(py: Python<'py>, g: &G, obj: &Bound<'py, PyAny>) -> PyResult<bool> {
    if is_exact_list(obj) || is_exact_tuple(obj) {
        return Ok(true);
    }
    if obj.is_none()
        || is_exact_str(obj)
        || is_exact_dict(obj)
        || is_true_or_false(obj)
        || is_exact_int(obj)
        || is_exact_float(obj)
    {
        return Ok(false);
    }
    let iter_not_str = (obj.hasattr(intern!(py, "__iter__"))?
        && !obj.hasattr(intern!(py, "strip"))?)
        || call1(g.utils_is_generator.bind(py), obj)?.is_truthy()?;
    Ok(iter_not_str && !obj.is_instance(g.abc_mapping.bind(py))?)
}

/// `utils.is_sequence_but_not_string(obj)`.
pub fn is_sequence_but_not_string(py: Python<'_>, g: &G, obj: &Bound<'_, PyAny>) -> PyResult<bool> {
    if is_exact_list(obj) || is_exact_tuple(obj) {
        return Ok(true);
    }
    if obj.is_none() || is_exact_dict(obj) {
        return Ok(false);
    }
    Ok(obj.is_instance(g.abc_sequence.bind(py))? && !is_str(obj) && !is_bytes(obj))
}

fn is_mapping(py: Python<'_>, g: &G, obj: &Bound<'_, PyAny>) -> PyResult<bool> {
    if is_exact_dict(obj) {
        return Ok(true);
    }
    if is_exact_list(obj) || is_exact_str(obj) || obj.is_none() {
        return Ok(false);
    }
    obj.is_instance(g.abc_mapping.bind(py))
}

fn class_name<'py>(py: Python<'py>, v: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    v.getattr(intern!(py, "__class__"))?
        .getattr(intern!(py, "__name__"))
}

fn exc_matches(py: Python<'_>, e: &PyErr, classes: &[&Bound<'_, PyAny>]) -> bool {
    let t = e.get_type(py);
    classes.iter().any(|c| t.is_subclass(c).unwrap_or(false))
}

// ===================================================================== Field.deserialize

/// `field.deserialize(value, [attr, data,] **kwargs)`; `ad` = Some((attr, data)) when the
/// caller passes them positionally (Schema._deserialize), None for inner fields.
pub fn field_deserialize<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    value: Bound<'py, PyAny>,
    ad: Option<(&Bound<'py, PyAny>, &Bound<'py, PyAny>)>,
    partial: PArg<'_, 'py>,
) -> FResult<Bound<'py, PyAny>> {
    match &fp.de {
        De::Py(b) => {
            stats::inc(&stats::CUSTOM_FIELD_CALLS);
            let mut args: Vec<&Bound<'py, PyAny>> = vec![&value];
            if let Some((a, d)) = ad {
                args.push(a);
                args.push(d);
            }
            let r = match partial {
                PArg::Absent => vcall(b.bind(py), &args, None)?,
                PArg::Val(p) => {
                    args.push(p);
                    vcall(b.bind(py), &args, Some(g.kw_partial.bind(py)))?
                }
            };
            Ok(r)
        }
        De::Native {
            validate_missing,
            required,
            allow_none,
            load_default,
            load_default_callable,
            pre_load,
            post_load,
            validation,
        } => {
            let missing = g.missing.bind(py);
            match validate_missing {
                ValidateMissing::Std => {
                    if value.is(missing) && *required {
                        return Err(make_error(py, g, fp, "required", &[]));
                    }
                    if value.is_none() && !*allow_none {
                        return Err(make_error(py, g, fp, "null", &[]));
                    }
                }
                ValidateMissing::NullOnly => {
                    if value.is_none() && !*allow_none {
                        return Err(make_error(py, g, fp, "null", &[]));
                    }
                }
                ValidateMissing::Py(b) => {
                    call1(b.bind(py), &value)?;
                }
            }
            if value.is(missing) {
                let ld = load_default.bind(py);
                return Ok(if *load_default_callable {
                    call0(ld)?
                } else {
                    ld.clone()
                });
            }
            let mut value = value;
            let pl = pre_load.bind(py);
            if !is_empty_list(pl) {
                for func in pl.try_iter()? {
                    value = call1(&func?, &value)?;
                }
            }
            if *allow_none && value.is_none() {
                return Ok(value);
            }
            let none = py.None().into_bound(py);
            let (a, d) = match ad {
                Some((a, d)) => (a.clone(), d.clone()),
                None => (none.clone(), none),
            };
            let mut output = de_value(py, g, fp, &value, &a, &d, partial)?;
            run_validation(py, g, fp, validation, &output)?;
            let pl = post_load.bind(py);
            if !is_empty_list(pl) {
                for func in pl.try_iter()? {
                    output = call1(&func?, &output)?;
                }
            }
            Ok(output)
        }
    }
}

fn run_validation<'py>(
    py: Python<'py>,
    g: &'static G,
    _fp: &FieldPlan,
    v: &Validation,
    output: &Bound<'py, PyAny>,
) -> FResult<()> {
    match v {
        Validation::None => Ok(()),
        Validation::Py(b) => {
            call1(b.bind(py), output)?;
            Ok(())
        }
        Validation::Native { list, compiled } => {
            let l = list.bind(py).cast::<PyList>().map_err(PyErr::from)?;
            let n = l.len();
            if n == 0 {
                return Ok(());
            }
            // Snapshot (And(*self.validators) copies the list into a tuple).
            let mut items: Vec<(Bound<'py, PyAny>, Option<&validators::VPlan>)> =
                Vec::with_capacity(n);
            for i in 0..n {
                let it = l.get_item(i)?;
                let p = match compiled.get(i) {
                    Some((o, p)) if o.as_ptr() == it.as_ptr() => Some(p),
                    _ => None,
                };
                items.push((it, p));
            }
            validators::run_and(py, g, items, output)
        }
    }
}

// ===================================================================== Field._deserialize

#[allow(clippy::too_many_arguments)]
fn de_value<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    value: &Bound<'py, PyAny>,
    attr: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
    partial: PArg<'_, 'py>,
) -> FResult<Bound<'py, PyAny>> {
    match &fp.de_kind {
        DeKind::Raw => Ok(value.clone()),
        DeKind::Py(b) => {
            stats::inc(&stats::CUSTOM_FIELD_CALLS);
            Ok(match partial {
                PArg::Absent => vcall(b.bind(py), &[value, attr, data], None)?,
                PArg::Val(p) => vcall(
                    b.bind(py),
                    &[value, attr, data, p],
                    Some(g.kw_partial.bind(py)),
                )?,
            })
        }
        DeKind::String => {
            if !(is_str(value) || is_bytes(value)) {
                return Err(make_error(py, g, fp, "invalid", &[]));
            }
            match ensure_text(py, value) {
                Ok(s) => Ok(s),
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyUnicodeDecodeError>(py) => {
                    Err(make_error_from(py, g, fp, "invalid_utf8", &[], || Some(e)))
                }
                Err(e) => Err(e.into()),
            }
        }
        DeKind::Uuid { validated } => match validated {
            Some(b) => Ok(call1(b.bind(py), value)?),
            None => uuid_validated(py, g, fp, value),
        },
        DeKind::Number { validated, format } => num_validated(py, g, fp, validated, format, value),
        DeKind::Boolean { truthy, falsy } => {
            let t = truthy.bind(py);
            if !t.is_truthy()? {
                return Ok(PyBool::new(py, value.is_truthy()?).to_owned().into_any());
            }
            let f = falsy.bind(py);
            let r = (|| -> PyResult<Option<bool>> {
                if t.contains(value)? {
                    return Ok(Some(true));
                }
                if f.contains(value)? {
                    return Ok(Some(false));
                }
                Ok(None)
            })();
            match r {
                Ok(Some(b)) => Ok(PyBool::new(py, b).to_owned().into_any()),
                Ok(None) => Err(make_error(py, g, fp, "invalid", &[("input", value)])),
                Err(e) if e.is_instance_of::<PyTypeError>(py) => Err(make_error_from(
                    py,
                    g,
                    fp,
                    "invalid",
                    &[("input", value)],
                    || Some(e),
                )),
                Err(e) => Err(e.into()),
            }
        }
        DeKind::Temporal {
            obj_type,
            obj_type_name,
            f,
            awareness,
        } => {
            let ret = if value.is_instance(obj_type.bind(py))? {
                value.clone()
            } else {
                let r = match f {
                    TempDeFn::Call(func) => call1(func.bind(py), value),
                    TempDeFn::Iso(which) => leaf::iso_parse(py, g, value, *which),
                    TempDeFn::Rfc => leaf::rfc_parse(py, g, value),
                    TempDeFn::Timestamp => leaf::from_timestamp(py, g, value, false),
                    TempDeFn::TimestampMs => leaf::from_timestamp(py, g, value, true),
                    TempDeFn::Strptime { fmt, which } => {
                        leaf::strptime(py, g, value, fmt.bind(py), *which)
                    }
                    TempDeFn::MakePy { func, fmt } => {
                        vcall(func.bind(py), &[value, fmt.bind(py)], None)
                    }
                };
                match r {
                    Ok(v) => v,
                    Err(e) => {
                        let te = py.get_type::<PyTypeError>().into_any();
                        let ae = py.get_type::<PyAttributeError>().into_any();
                        let ve = py.get_type::<PyValueError>().into_any();
                        let oe = py.get_type::<PyOverflowError>().into_any();
                        if exc_matches(py, &e, &[&te, &ae, &ve, &oe]) {
                            return Err(make_error_from(
                                py,
                                g,
                                fp,
                                "invalid",
                                &[("input", value), ("obj_type", obj_type_name.bind(py))],
                                || Some(e),
                            ));
                        }
                        return Err(e.into());
                    }
                }
            };
            match awareness {
                Awareness::None => Ok(ret),
                Awareness::Naive {
                    timezone,
                    awareness,
                } => {
                    if is_aware(py, &ret)? {
                        let tz = timezone.bind(py);
                        if tz.is_none() {
                            return Err(make_error(
                                py,
                                g,
                                fp,
                                "invalid_awareness",
                                &[
                                    ("awareness", awareness.bind(py)),
                                    ("obj_type", obj_type_name.bind(py)),
                                ],
                            ));
                        }
                        let conv = ret.call_method1(intern!(py, "astimezone"), (tz,))?;
                        let kw = PyDict::new(py);
                        kw.set_item(intern!(py, "tzinfo"), py.None())?;
                        return Ok(conv.call_method(intern!(py, "replace"), (), Some(&kw))?);
                    }
                    Ok(ret)
                }
                Awareness::Aware {
                    default_tz,
                    awareness,
                } => {
                    if !is_aware(py, &ret)? {
                        let tz = default_tz.bind(py);
                        if tz.is_none() {
                            return Err(make_error(
                                py,
                                g,
                                fp,
                                "invalid_awareness",
                                &[
                                    ("awareness", awareness.bind(py)),
                                    ("obj_type", obj_type_name.bind(py)),
                                ],
                            ));
                        }
                        let kw = PyDict::new(py);
                        kw.set_item(intern!(py, "tzinfo"), tz)?;
                        return Ok(ret.call_method(intern!(py, "replace"), (), Some(&kw))?);
                    }
                    Ok(ret)
                }
            }
        }
        DeKind::TimeDelta { precision } => {
            if value.is_instance(g.timedelta_cls.bind(py))? {
                return Ok(value.clone());
            }
            if is_true_or_false(value) {
                return Err(make_error(py, g, fp, "invalid", &[("input", value)]));
            }
            let f = match py_float(value) {
                Ok(f) => f,
                Err(e)
                    if e.is_instance_of::<PyTypeError>(py)
                        || e.is_instance_of::<PyValueError>(py) =>
                {
                    return Err(make_error_from(py, g, fp, "invalid", &[], || Some(e)))
                }
                Err(e) if e.is_instance_of::<PyOverflowError>(py) => {
                    return Err(make_error_from(py, g, fp, "too_large", &[], || Some(e)))
                }
                Err(e) => return Err(e.into()),
            };
            match leaf::make_timedelta(py, g, precision.bind(py), &f) {
                Ok(td) => Ok(td),
                Err(e)
                    if e.is_instance_of::<PyOverflowError>(py)
                        || e.is_instance_of::<PyValueError>(py) =>
                {
                    Err(make_error_from(py, g, fp, "invalid", &[], || Some(e)))
                }
                Err(e) => Err(e.into()),
            }
        }
        DeKind::Mapping {
            mapping_type,
            key,
            value: vf,
            any_field,
        } => de_mapping(py, g, fp, mapping_type, key, vf, *any_field, value, partial),
        DeKind::List(inner) => {
            if !is_collection(py, g, value)? {
                return Err(make_error(py, g, fp, "invalid", &[]));
            }
            let result = PyList::empty(py);
            let mut errors: Option<Bound<'py, PyDict>> = None;
            // `self.inner.deserialize(each)` reads `self.inner` per item: once user code may
            // have changed it (mutation mark moved), the remaining items read it live.
            let mark = crate::watch::mutation_mark();
            for (idx, each) in value.try_iter()?.enumerate() {
                let each = each?;
                let r = if crate::watch::mutation_mark() != mark {
                    let inner_now = gat!(fp.field.bind(py), "inner")?;
                    py_field_deserialize(py, &inner_now, each, partial)
                } else {
                    field_deserialize(py, g, inner, each, None, partial)
                };
                match r {
                    Ok(v) => result.append(v)?,
                    Err(f) => {
                        let inv = f.catch(py, g)?;
                        let vd = inv.valid_data(py)?;
                        if !vd.is_none() {
                            result.append(vd)?;
                        }
                        let e = errors.get_or_insert_with(|| PyDict::new(py));
                        e.set_item(idx, inv.messages(py)?)?;
                    }
                }
            }
            if let Some(e) = errors {
                return Err(Fail::Invalid(Invalid::with(
                    e.into_any().unbind(),
                    Some(result.into_any().unbind()),
                )));
            }
            Ok(result.into_any())
        }
        DeKind::Tuple {
            fields,
            list,
            validate_length,
            validate_length_obj,
        } => {
            if !is_sequence_but_not_string(py, g, value)? {
                return Err(make_error(py, g, fp, "invalid", &[]));
            }
            match validate_length {
                Some(p) => validators::run(py, g, p, value)?,
                None => {
                    call1(validate_length_obj.bind(py), value)?;
                }
            }
            let kw = PyDict::new(py);
            kw.set_item(intern!(py, "strict"), true)?;
            let z = g
                .builtin_zip
                .bind(py)
                .call((list.bind(py), value), Some(&kw))?;
            let mut result: Vec<Bound<'py, PyAny>> = Vec::new();
            let mut errors: Option<Bound<'py, PyDict>> = None;
            for (idx, pair) in z.try_iter()?.enumerate() {
                let pair = pair?;
                let t = pair.cast::<PyTuple>().map_err(PyErr::from)?;
                let f = t.get_item(0)?;
                let each = t.get_item(1)?;
                let r = match fields.get(idx) {
                    Some(fpi) if fpi.field.as_ptr() == f.as_ptr() => {
                        field_deserialize(py, g, fpi, each, None, partial)
                    }
                    _ => py_field_deserialize(py, &f, each, partial),
                };
                match r {
                    Ok(v) => result.push(v),
                    Err(fl) => {
                        let inv = fl.catch(py, g)?;
                        let vd = inv.valid_data(py)?;
                        if !vd.is_none() {
                            result.push(vd);
                        }
                        let e = errors.get_or_insert_with(|| PyDict::new(py));
                        e.set_item(idx, inv.messages(py)?)?;
                    }
                }
            }
            if let Some(e) = errors {
                let vd = PyList::new(py, result)?;
                return Err(Fail::Invalid(Invalid::with(
                    e.into_any().unbind(),
                    Some(vd.into_any().unbind()),
                )));
            }
            Ok(PyTuple::new(py, result)?.into_any())
        }
        DeKind::Nested(n) => {
            let schema = resolve_nested(py, n)?;
            test_collection(py, g, fp, &schema, n, value)?;
            nested_load(py, g, &schema, n, value.clone(), partial)
        }
        DeKind::Pluck {
            nested,
            field_name,
            many,
        } => {
            let schema = resolve_nested(py, nested)?;
            test_collection(py, g, fp, &schema, nested, value)?;
            let v = if *many {
                let out = PyList::empty(py);
                for v in value.try_iter()? {
                    let v = v?;
                    // `self._field_data_key` is evaluated per item, as in the comprehension
                    let key = pluck_key(py, &schema, field_name.bind(py))?;
                    let d = PyDict::new(py);
                    d.set_item(&key, v)?;
                    out.append(d)?;
                }
                out.into_any()
            } else {
                let key = pluck_key(py, &schema, field_name.bind(py))?;
                let d = PyDict::new(py);
                d.set_item(&key, value)?;
                d.into_any()
            };
            nested_load(py, g, &schema, nested, v, partial)
        }
        DeKind::Ip(cls) => {
            let r = (|| -> PyResult<Option<Bound<'py, PyAny>>> {
                let text = ensure_text(py, value)?;
                let kind = match cls {
                    IpCls::V4 => 0,
                    IpCls::V6 => 1,
                    IpCls::Any => 2,
                    IpCls::Call(c) => return Ok(Some(call1(c.bind(py), &text)?)),
                };
                match leaf::parse_ip(py, g, &text, kind)? {
                    Some(Ok(v)) => Ok(Some(v)),
                    Some(Err(())) => Ok(None),
                    None => {
                        let c = match kind {
                            0 => g.ipv4addr.bind(py),
                            1 => g.ipv6addr.bind(py),
                            _ => g.ip_address.bind(py),
                        };
                        Ok(Some(call1(c, &text)?))
                    }
                }
            })();
            match r {
                Ok(Some(v)) => Ok(v),
                Ok(None) => Err(make_error_from(py, g, fp, "invalid_ip", &[], || {
                    // The natively rejected text: the reference's constructor call raises the
                    // handled ValueError.
                    let c = match cls {
                        IpCls::V4 => g.ipv4addr.bind(py),
                        IpCls::V6 => g.ipv6addr.bind(py),
                        _ => g.ip_address.bind(py),
                    };
                    ensure_text(py, value).and_then(|t| call1(c, &t)).err()
                })),
                Err(e)
                    if e.is_instance_of::<PyValueError>(py)
                        || e.is_instance_of::<PyTypeError>(py) =>
                {
                    Err(make_error_from(py, g, fp, "invalid_ip", &[], || Some(e)))
                }
                Err(e) => Err(e.into()),
            }
        }
        DeKind::IpIface(cls) => {
            let r = ensure_text(py, value).and_then(|t| call1(cls.bind(py), &t));
            match r {
                Ok(v) => Ok(v),
                Err(e)
                    if e.is_instance_of::<PyValueError>(py)
                        || e.is_instance_of::<PyTypeError>(py) =>
                {
                    Err(make_error_from(
                        py,
                        g,
                        fp,
                        "invalid_ip_interface",
                        &[],
                        || Some(e),
                    ))
                }
                Err(e) => Err(e.into()),
            }
        }
        DeKind::Enum {
            enum_cls,
            by_value,
            inner,
            choices_text,
        } => {
            let ec = enum_cls.bind(py);
            if value.is_instance(ec)? {
                return Ok(value.clone());
            }
            let val = de_value(py, g, inner, value, attr, data, partial)?;
            if *by_value {
                match call1(ec, &val) {
                    Ok(v) => Ok(v),
                    Err(e) if e.is_instance_of::<PyValueError>(py) => Err(make_error_from(
                        py,
                        g,
                        fp,
                        "unknown",
                        &[("choices", choices_text.bind(py))],
                        || Some(e),
                    )),
                    Err(e) => Err(e.into()),
                }
            } else {
                match ec.get_item(&val) {
                    Ok(v) => Ok(v),
                    Err(e) if e.is_instance_of::<PyKeyError>(py) => Err(make_error_from(
                        py,
                        g,
                        fp,
                        "unknown",
                        &[("choices", choices_text.bind(py))],
                        || Some(e),
                    )),
                    Err(e) => Err(e.into()),
                }
            }
        }
        DeKind::Method(m) => match m {
            Some(f) => Ok(call1(f.bind(py), value)?),
            None => Ok(value.clone()),
        },
        DeKind::Function { func, truthy } => {
            if *truthy {
                Ok(call1(func.bind(py), value)?)
            } else {
                Ok(value.clone())
            }
        }
        DeKind::Constant(c) => Ok(c.bind(py).clone()),
    }
}

fn is_aware(py: Python<'_>, dt: &Bound<'_, PyAny>) -> PyResult<bool> {
    let tz = dt.getattr(intern!(py, "tzinfo"))?;
    if tz.is_none() {
        return Ok(false);
    }
    Ok(!tz.call_method1(intern!(py, "utcoffset"), (dt,))?.is_none())
}

fn uuid_validated<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    value: &Bound<'py, PyAny>,
) -> FResult<Bound<'py, PyAny>> {
    let cls = g.uuid_cls.bind(py);
    if value.is_instance(cls)? {
        return Ok(value.clone());
    }
    if is_exact_str(value) {
        match leaf::parse_uuid_str(py, g, value)? {
            Some(leaf::UuidParse::Ok(u)) => return Ok(u),
            Some(leaf::UuidParse::Invalid) => {
                // The reference's `uuid.UUID(value)` raises the handled ValueError.
                return Err(make_error_from(py, g, fp, "invalid_uuid", &[], || {
                    call1(cls, value).err()
                }));
            }
            None => {}
        }
    }
    let r = if is_bytes(value) && value.len()? == 16 {
        let kw = PyDict::new(py);
        kw.set_item(intern!(py, "bytes"), value)?;
        cls.call((), Some(&kw))
    } else {
        call1(cls, value)
    };
    match r {
        Ok(u) => Ok(u),
        Err(e)
            if e.is_instance_of::<PyValueError>(py)
                || e.is_instance_of::<PyAttributeError>(py)
                || e.is_instance_of::<PyTypeError>(py) =>
        {
            Err(make_error_from(py, g, fp, "invalid_uuid", &[], || Some(e)))
        }
        Err(e) => Err(e.into()),
    }
}

/// `Number._validated` (+ Integer / Float / Decimal overrides).
fn num_validated<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    v: &NumValidated,
    format: &NumFormat,
    value: &Bound<'py, PyAny>,
) -> FResult<Bound<'py, PyAny>> {
    let base = |value: &Bound<'py, PyAny>| -> FResult<Bound<'py, PyAny>> {
        if is_true_or_false(value) {
            return Err(make_error(py, g, fp, "invalid", &[("input", value)]));
        }
        match format_num(py, g, format, value) {
            Ok(n) => Ok(n),
            Err(e)
                if e.is_instance_of::<PyTypeError>(py) || e.is_instance_of::<PyValueError>(py) =>
            {
                Err(make_error_from(
                    py,
                    g,
                    fp,
                    "invalid",
                    &[("input", value)],
                    || Some(e),
                ))
            }
            Err(e) if e.is_instance_of::<PyOverflowError>(py) => Err(make_error_from(
                py,
                g,
                fp,
                "too_large",
                &[("input", value)],
                || Some(e),
            )),
            Err(e) => Err(e.into()),
        }
    };
    match v {
        NumValidated::Py(b) => Ok(call1(b.bind(py), value)?),
        NumValidated::Number => base(value),
        NumValidated::Integer { strict } => {
            if *strict
                && !(is_exact_int(value) || value.is_instance(g.numbers_integral.bind(py))?)
            {
                return Err(make_error(py, g, fp, "invalid", &[("input", value)]));
            }
            base(value)
        }
        NumValidated::Float { allow_nan_is_false } => {
            let num = base(value)?;
            if *allow_nan_is_false {
                let special = if is_exact_float(&num) {
                    let x: f64 = num.extract()?;
                    x.is_nan() || x.is_infinite()
                } else {
                    let math = py.import("math")?;
                    math.getattr("isnan")?.call1((&num,))?.is_truthy()?
                        || num.eq(f64::INFINITY.into_pyobject(py)?)?
                        || num.eq(f64::NEG_INFINITY.into_pyobject(py)?)?
                };
                if special {
                    return Err(make_error(py, g, fp, "special", &[]));
                }
            }
            Ok(num)
        }
        NumValidated::Decimal { allow_nan } => {
            let num = match base(value) {
                Ok(n) => n,
                Err(Fail::Py(e))
                    if e.get_type(py)
                        .is_subclass(g.decimal_invalid_op.bind(py))
                        .unwrap_or(false) =>
                {
                    return Err(make_error_from(py, g, fp, "invalid", &[], || Some(e)));
                }
                Err(f) => return Err(f),
            };
            if !*allow_nan
                && (num.call_method0(intern!(py, "is_nan"))?.is_truthy()?
                    || num.call_method0(intern!(py, "is_infinite"))?.is_truthy()?)
            {
                return Err(make_error(py, g, fp, "special", &[]));
            }
            Ok(num)
        }
    }
}

/// `field.deserialize(each, **kwargs)` through Python (kwargs: `partial`, when given).
fn py_field_deserialize<'py>(
    py: Python<'py>,
    f: &Bound<'py, PyAny>,
    each: Bound<'py, PyAny>,
    partial: PArg<'_, 'py>,
) -> FResult<Bound<'py, PyAny>> {
    let r = match partial {
        PArg::Absent => f.call_method1(intern!(py, "deserialize"), (each,)),
        PArg::Val(p) => {
            let kw = PyDict::new(py);
            kw.set_item(intern!(py, "partial"), p)?;
            f.call_method(intern!(py, "deserialize"), (each,), Some(&kw))
        }
    };
    r.map_err(Fail::Py)
}

#[allow(clippy::too_many_arguments)]
fn de_mapping<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    mapping_type: &Option<Obj>,
    key_field: &Option<std::sync::Arc<FieldPlan>>,
    value_field: &Option<std::sync::Arc<FieldPlan>>,
    any_field: bool,
    value: &Bound<'py, PyAny>,
    partial: PArg<'_, 'py>,
) -> FResult<Bound<'py, PyAny>> {
    if !is_mapping(py, g, value)? {
        return Err(make_error(py, g, fp, "invalid", &[]));
    }
    let mt = match mapping_type {
        Some(m) => m.bind(py).clone(),
        None => py.get_type::<PyDict>().into_any(),
    };
    if !any_field {
        return Ok(call1(&mt, value)?);
    }
    // `errors = collections.defaultdict(dict)` (the exact type surfaces in error messages)
    static DEFAULTDICT: pyo3::sync::PyOnceLock<Obj> = pyo3::sync::PyOnceLock::new();
    let dd = DEFAULTDICT.get_or_try_init(py, || -> PyResult<Obj> {
        Ok(py
            .import(intern!(py, "collections"))?
            .getattr(intern!(py, "defaultdict"))?
            .unbind())
    })?;
    let errors = dd.bind(py).call1((py.get_type::<PyDict>(),))?;
    let sub = |key: &Bound<'py, PyAny>| -> PyResult<Bound<'py, PyAny>> { errors.get_item(key) };
    // `Mapping._deserialize` reads `self.key_field` / `self.value_field` per item and
    // `self.mapping_type` once; after user code may have changed them (mutation mark moved),
    // they are read live from the field.
    let field = fp.field.bind(py);
    let mark = crate::watch::mutation_mark();
    let moved = || crate::watch::mutation_mark() != mark;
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
                let r = if moved() {
                    py_field_deserialize(py, &gat!(field, "key_field")?, k.clone(), partial)
                } else {
                    field_deserialize(py, g, kf, k.clone(), None, partial)
                };
                match r {
                    Ok(v) => keys.set_item(&k, v)?,
                    Err(f) => {
                        let inv = f.catch(py, g)?;
                        sub(&k)?.set_item(intern!(py, "key"), inv.messages(py)?)?;
                    }
                }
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
    match value_field {
        _ if value_is_none => {
            for (k, v) in items {
                if let Some(sk) = keys.get_item(&k)? {
                    setitem(&result, &sk, &v)?;
                }
            }
        }
        _ => {
            for (k, v) in items {
                let r = match value_field {
                    Some(vf) if !moved() => field_deserialize(py, g, vf, v, None, partial),
                    _ => py_field_deserialize(py, &gat!(field, "value_field")?, v, partial),
                };
                match r {
                    Err(f) => {
                        let inv = f.catch(py, g)?;
                        sub(&k)?.set_item(intern!(py, "value"), inv.messages(py)?)?;
                        let vd = inv.valid_data(py)?;
                        if !vd.is_none() {
                            if let Some(sk) = keys.get_item(&k)? {
                                setitem(&result, &sk, &vd)?;
                            }
                        }
                    }
                    Ok(dv) => {
                        if let Some(sk) = keys.get_item(&k)? {
                            setitem(&result, &sk, &dv)?;
                        }
                    }
                }
            }
        }
    }
    if errors.is_truthy()? {
        return Err(Fail::Invalid(Invalid::with(
            errors.unbind(),
            Some(result.unbind()),
        )));
    }
    Ok(result)
}

/// `Nested._test_collection(value)`.
fn test_collection<'py>(
    py: Python<'py>,
    g: &'static G,
    fp: &FieldPlan,
    schema: &Bound<'py, PyAny>,
    n: &NestedP,
    value: &Bound<'py, PyAny>,
) -> FResult<()> {
    let sm = schema.getattr(intern!(py, "many"))?;
    let many = if sm.is_truthy()? {
        true
    } else {
        n.many.bind(py).is_truthy()?
    };
    if many && !is_collection(py, g, value)? {
        let tn = class_name(py, value)?;
        return Err(make_error(
            py,
            g,
            fp,
            "type",
            &[("input", value), ("type", &tn)],
        ));
    }
    Ok(())
}

/// `Nested._load(value, partial=partial)`.
fn nested_load<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    n: &NestedP,
    value: Bound<'py, PyAny>,
    partial: PArg<'_, 'py>,
) -> FResult<Bound<'py, PyAny>> {
    let none = py.None().into_bound(py);
    let p = match partial {
        PArg::Absent => none.clone(),
        PArg::Val(p) => p.clone(),
    };
    let unknown = n.unknown.bind(py);
    let plan = get_plan(py, g, schema)?;
    let pl = &plan.get().plan;
    let r = if pl.load_entry_ok {
        stats::inc(&stats::NATIVE_NESTED);
        do_load(py, g, schema, pl, &value, &none, &p, unknown, true, false)
    } else {
        stats::inc(&stats::PY_FALLBACK);
        vcall(
            &schema.getattr(intern!(py, "load"))?,
            &[&value, unknown, &p],
            Some(g.kw_unknown_partial.bind(py)),
        )
        .map_err(Fail::Py)
    };
    match r {
        Ok(v) => Ok(v),
        Err(f) => {
            let inv = f.catch(py, g)?;
            let vd = inv.valid_data(py)?;
            Err(Fail::Invalid(Invalid::with(
                inv.messages(py)?.unbind(),
                if vd.is_none() {
                    None
                } else {
                    Some(vd.unbind())
                },
            )))
        }
    }
}

// ===================================================================== Schema._do_load

/// `Schema._do_load(data, many=, partial=, unknown=, postprocess=)`.
/// `top`: materialise the final ValidationError (with `data=`) as the reference does;
/// nested loads keep it native unless `handle_error` is overridden.
#[allow(clippy::too_many_arguments)]
pub fn do_load<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    data: &Bound<'py, PyAny>,
    many: &Bound<'py, PyAny>,
    partial: &Bound<'py, PyAny>,
    unknown: &Bound<'py, PyAny>,
    postprocess: bool,
    top: bool,
) -> FResult<Bound<'py, PyAny>> {
    let _guard = RecursionGuard::enter(py)?;
    let mut store = ErrorStore::new();
    let mut errors: Option<Bound<'py, PyAny>> = None; // `errors = {}` initially
    let many_obj = if many.is_none() {
        schema.getattr(intern!(py, "many"))?
    } else {
        PyBool::new(py, many.is_truthy()?).to_owned().into_any()
    };
    let unknown = if unknown.is_none() {
        schema.getattr(intern!(py, "unknown"))?
    } else {
        unknown.clone()
    };
    let partial = if partial.is_none() {
        schema.getattr(intern!(py, "partial"))?
    } else {
        partial.clone()
    };
    let many_t = many_obj.is_truthy()?;
    let mut result: Option<Bound<'py, PyAny>> = None;
    let mut processed: Option<Bound<'py, PyAny>> = None;

    let pre = &plan.hook(py, H_PRE_LOAD)?;
    if pre.is_truthy()? {
        let r = invoke_processors(
            py,
            g,
            schema,
            pre,
            true,
            data.clone(),
            &many_obj,
            data,
            Some((&partial, &unknown)),
        )
        .and_then(|d| {
            let pre = plan.hook_now(py, schema, H_PRE_LOAD)?;
            invoke_processors(
                py,
                g,
                schema,
                &pre,
                false,
                d,
                &many_obj,
                data,
                Some((&partial, &unknown)),
            )
        });
        match r {
            Ok(d) => processed = Some(d),
            Err(e) => {
                let inv = Fail::Py(e).catch(py, g)?;
                errors = Some(normalized_messages(py, g, &inv)?);
                result = Some(py.None().into_bound(py));
            }
        }
    } else {
        processed = Some(data.clone());
    }

    let errors_truthy = match &errors {
        Some(e) => e.is_truthy()?,
        None => false,
    };
    if !errors_truthy {
        let Some(processed) = processed else {
            return Err(Fail::Py(PyUnboundLocalError::new_err("cannot access local variable 'processed_data' where it is not associated with a value")));
        };
        let res = deserialize(
            py, g, schema, plan, &mut store, &processed, many_t, &partial, &unknown, None,
        )?;
        invoke_field_validators(py, g, schema, plan, &mut store, &res, many_t)?;
        let vs = &plan.hook_now(py, schema, H_VALIDATES_SCHEMA)?;
        if vs.is_truthy()? {
            let field_errors = store.truthy()?;
            invoke_schema_validators(
                py,
                g,
                schema,
                plan,
                &mut store,
                vs,
                true,
                &res,
                data,
                &many_obj,
                &partial,
                &unknown,
                field_errors,
            )?;
            let vs = &plan.hook_now(py, schema, H_VALIDATES_SCHEMA)?;
            invoke_schema_validators(
                py,
                g,
                schema,
                plan,
                &mut store,
                vs,
                false,
                &res,
                data,
                &many_obj,
                &partial,
                &unknown,
                field_errors,
            )?;
        }
        let errs = store.errors(py);
        let mut res = res;
        if !errs.is_truthy()? && postprocess {
            let post = &plan.hook_now(py, schema, H_POST_LOAD)?;
            if post.is_truthy()? {
                let r = invoke_processors(
                    py,
                    g,
                    schema,
                    post,
                    true,
                    res.clone(),
                    &many_obj,
                    data,
                    Some((&partial, &unknown)),
                )
                .and_then(|d| {
                    let post = plan.hook_now(py, schema, H_POST_LOAD)?;
                    invoke_processors(
                        py,
                        g,
                        schema,
                        &post,
                        false,
                        d,
                        &many_obj,
                        data,
                        Some((&partial, &unknown)),
                    )
                });
                match r {
                    Ok(d) => {
                        res = d;
                        errors = Some(errs);
                    }
                    Err(e) => {
                        let inv = Fail::Py(e).catch(py, g)?;
                        errors = Some(normalized_messages(py, g, &inv)?);
                    }
                }
            } else {
                errors = Some(errs);
            }
        } else {
            errors = Some(errs);
        }
        result = Some(res);
    }
    let result = result.unwrap_or_else(|| py.None().into_bound(py));
    let errors = errors.unwrap_or_else(|| PyDict::new(py).into_any());
    if errors.is_truthy()? {
        // `self.handle_error` as the reference reads it now (only the base no-op is skipped).
        let handle_error = if plan.stale() {
            let he = schema.getattr(intern!(py, "handle_error"))?;
            let base = match he.getattr(intern!(py, "__func__")) {
                Ok(f) => f.is(g.s_handle_error.bind(py)),
                Err(_) => false,
            };
            if base {
                None
            } else {
                Some(he.unbind())
            }
        } else {
            plan.handle_error.as_ref().map(|h| h.clone_ref(py))
        };
        if top || handle_error.is_some() {
            let exc = vcall(
                g.validation_error.bind(py),
                &[&errors, data, &result],
                Some(g.kw_data_valid_data.bind(py)),
            )?;
            if let Some(he) = &handle_error {
                let kw = PyDict::new(py);
                kw.set_item(intern!(py, "many"), &many_obj)?;
                kw.set_item(intern!(py, "partial"), &partial)?;
                he.bind(py).call((&exc, data), Some(&kw))?;
            }
            return Err(Fail::Py(raise_instance(py, &exc)));
        }
        let vd = if result.is_none() {
            None
        } else {
            Some(result.unbind())
        };
        return Err(Fail::Invalid(Invalid::with(errors.unbind(), vd)));
    }
    Ok(result)
}

/// `err.normalized_messages()`.
fn normalized_messages<'py>(py: Python<'py>, g: &G, inv: &Invalid) -> PyResult<Bound<'py, PyAny>> {
    match inv {
        Invalid::Exc(e) => e.bind(py).call_method0(intern!(py, "normalized_messages")),
        Invalid::Native { messages, .. } => {
            let m = messages.bind(py);
            if is_dict(m) {
                Ok(m.clone())
            } else {
                let d = PyDict::new(py);
                d.set_item(g.schema_key.bind(py), m)?;
                Ok(d.into_any())
            }
        }
    }
}

/// `Schema._deserialize(...)`.
#[allow(clippy::too_many_arguments)]
fn deserialize<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    store: &mut ErrorStore<'py>,
    data: &Bound<'py, PyAny>,
    many: bool,
    partial: &Bound<'py, PyAny>,
    unknown: &Bound<'py, PyAny>,
    index: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    if plan.stale() {
        return py_deserialize(py, schema, store, data, many, partial, unknown, index);
    }
    let index = if plan.index_errors { index } else { None };
    let schema_key = g.schema_key.bind(py);
    if many {
        if !is_sequence_but_not_string(py, g, data)? {
            let msg = plan.error_messages.bind(py).get_item(intern!(py, "type"))?;
            store.store(py, g, PyList::new(py, [msg])?.as_any(), schema_key, index)?;
            return Ok(PyList::empty(py).into_any());
        }
        let out = PyList::empty(py);
        for (idx, d) in data.try_iter()?.enumerate() {
            let d = d?;
            let i = idx.into_pyobject(py)?.into_any();
            out.append(deserialize(
                py,
                g,
                schema,
                plan,
                store,
                &d,
                false,
                partial,
                unknown,
                Some(&i),
            )?)?;
        }
        return Ok(out.into_any());
    }
    let ret = match &plan.dict_class {
        None => PyDict::new(py).into_any(),
        Some(c) => call0(c.bind(py))?,
    };
    if plan.stale() {
        // `self.error_messages` / `self.load_fields` are read after `self.dict_class()`.
        let ctx = ResumeCtx::new(py, g, schema, data, partial, unknown, index)?;
        if !is_mapping(py, g, data)? {
            let msg = schema
                .getattr(intern!(py, "error_messages"))?
                .get_item(intern!(py, "type"))?;
            store.store(py, g, PyList::new(py, [msg])?.as_any(), schema_key, index)?;
            return Ok(ret);
        }
        let d = schema.getattr(intern!(py, "load_fields"))?;
        return deserialize_resume(py, plan, store, &ctx, ret, &d, None, None, None);
    }
    if !is_mapping(py, g, data)? {
        let msg = plan.error_messages.bind(py).get_item(intern!(py, "type"))?;
        store.store(py, g, PyList::new(py, [msg])?.as_any(), schema_key, index)?;
        return Ok(ret);
    }
    let missing = g.missing.bind(py);
    let partial_true = partial.is(PyBool::new(py, true).as_any());
    let partial_none = partial.is_none();
    let partial_is_collection = if partial_none || is_true_or_false(partial) {
        false
    } else {
        is_collection(py, g, partial)?
    };
    let data_exact = is_exact_dict(data);
    let ddict = if data_exact {
        Some(data.cast::<PyDict>().map_err(PyErr::from)?)
    } else {
        None
    };
    let mut lp = crate::loops::FieldLoop::start(py, plan.load_fields_obj.bind(py))?;
    for (i, e) in plan.load_fields.iter().enumerate() {
        lp.step(i)?;
        let field_name = e.field_name.bind(py);
        let raw = match ddict {
            Some(d) => d.get_item(field_name)?.unwrap_or_else(|| missing.clone()),
            None => data.call_method1(intern!(py, "get"), (field_name, missing))?,
        };
        if raw.is(missing)
            && (partial_true
                || (partial_is_collection && partial.contains(e.attr_name.bind(py))?))
        {
            continue;
        }
        let sub_partial;
        let parg = if partial_is_collection {
            let prefix = e.attr_name.bind(py).add(".")?;
            let len_prefix = prefix.len()?;
            let sp = PyList::empty(py);
            for f in partial.try_iter()? {
                let f = f?;
                if f.call_method1(intern!(py, "startswith"), (&prefix,))?
                    .is_truthy()?
                {
                    let sl = pyo3::types::PySlice::new(py, len_prefix as isize, isize::MAX, 1);
                    sp.append(f.get_item(sl)?)?;
                }
            }
            sub_partial = sp.into_any();
            PArg::Val(&sub_partial)
        } else if !partial_none {
            PArg::Val(partial)
        } else {
            PArg::Absent
        };
        // _call_and_store(getter, raw_value, field_name=field_name, error_store, index)
        let value = match field_deserialize(py, g, &e.fp, raw, Some((field_name, data)), parg) {
            Ok(v) => v,
            Err(f) => {
                let inv = f.catch(py, g)?;
                store.store(py, g, &inv.messages(py)?, field_name, index)?;
                let vd = inv.valid_data(py)?;
                if vd.is_truthy()? {
                    vd
                } else {
                    missing.clone()
                }
            }
        };
        if plan.stale() {
            let ctx = ResumeCtx::new(py, g, schema, data, partial, unknown, index)?;
            let d = plan.load_fields_obj.bind(py).clone();
            let it = lp.resume_iter();
            return deserialize_resume(
                py,
                plan,
                store,
                &ctx,
                ret,
                &d,
                Some(i + 1),
                Some((e, value)),
                it,
            );
        }
        if !value.is(missing) {
            set_value(py, &ret, &e.target, &value)?;
        }
    }
    if py_ne(unknown, g.exclude.bind(py))? {
        let Some(keys) = plan.load_keys.as_ref() else {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "native plan without load keys",
            ));
        };
        let keys = keys.bind(py);
        let keys_set = keys.cast::<PySet>().map_err(PyErr::from)?;
        // Fast path: no unknown keys at all (the result set would be empty).
        let any_unknown = match ddict {
            Some(d) => {
                let mut found = false;
                for (k, _) in d.iter() {
                    if !keys_set.contains(&k)? {
                        found = true;
                        break;
                    }
                }
                found
            }
            None => true,
        };
        if any_unknown {
            // `set(data) - fields` (PySet_New(data) reproduces the reference table layout and
            // therefore the iteration order of the difference).
            let data_set = py.get_type::<PySet>().call1((data,))?;
            let diff = data_set.sub(keys_set)?;
            let is_include = py_eq(unknown, g.include.bind(py))?;
            for key in diff.try_iter()? {
                let key = key?;
                let value = data.get_item(&key)?;
                if is_include {
                    setitem(&ret, &key, &value)?;
                } else if py_eq(unknown, g.raise_.bind(py))? {
                    let msg = plan
                        .error_messages
                        .bind(py)
                        .get_item(intern!(py, "unknown"))?;
                    store.store(py, g, PyList::new(py, [msg])?.as_any(), &key, index)?;
                }
            }
        }
    }
    Ok(ret)
}

/// The reference method `self._deserialize(data, error_store=..., ...)`, run with a Python
/// `ErrorStore` that shares this native store's errors (used once the plan is stale).
#[allow(clippy::too_many_arguments)]
fn py_deserialize<'py>(
    py: Python<'py>,
    schema: &Bound<'py, PyAny>,
    store: &mut ErrorStore<'py>,
    data: &Bound<'py, PyAny>,
    many: bool,
    partial: &Bound<'py, PyAny>,
    unknown: &Bound<'py, PyAny>,
    index: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    stats::inc(&stats::PY_FALLBACK);
    let pes = py
        .import(intern!(py, "marshmallow.error_store"))?
        .getattr(intern!(py, "ErrorStore"))?
        .call0()?;
    pes.setattr(intern!(py, "errors"), store.errors(py))?;
    let kw = PyDict::new(py);
    kw.set_item(intern!(py, "error_store"), &pes)?;
    kw.set_item(intern!(py, "many"), many)?;
    kw.set_item(intern!(py, "partial"), partial)?;
    kw.set_item(intern!(py, "unknown"), unknown)?;
    kw.set_item(intern!(py, "index"), index)?;
    let r = schema.call_method(intern!(py, "_deserialize"), (data,), Some(&kw));
    store.errors = Some(pes.getattr(intern!(py, "errors"))?);
    r
}

/// Per-item context of a resumed `Schema._deserialize` loop.
struct ResumeCtx<'a, 'py> {
    g: &'static G,
    schema: &'a Bound<'py, PyAny>,
    data: &'a Bound<'py, PyAny>,
    partial: &'a Bound<'py, PyAny>,
    unknown: &'a Bound<'py, PyAny>,
    /// `index if self.opts.index_errors else None`, evaluated when the item started
    index: Option<&'a Bound<'py, PyAny>>,
    partial_true: bool,
    partial_is_collection: bool,
}

impl<'a, 'py> ResumeCtx<'a, 'py> {
    fn new(
        py: Python<'py>,
        g: &'static G,
        schema: &'a Bound<'py, PyAny>,
        data: &'a Bound<'py, PyAny>,
        partial: &'a Bound<'py, PyAny>,
        unknown: &'a Bound<'py, PyAny>,
        index: Option<&'a Bound<'py, PyAny>>,
    ) -> PyResult<Self> {
        let partial_is_collection = if partial.is_none() || is_true_or_false(partial) {
            false
        } else {
            is_collection(py, g, partial)?
        };
        Ok(ResumeCtx {
            g,
            schema,
            data,
            partial,
            unknown,
            index,
            partial_true: partial.is(PyBool::new(py, true).as_any()),
            partial_is_collection,
        })
    }
}

/// `[f[len(prefix):] for f in partial if f.startswith(prefix)]` with `prefix = attr_name + "."`.
fn sub_partial<'py>(
    py: Python<'py>,
    partial: &Bound<'py, PyAny>,
    attr_name: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let prefix = attr_name.add(".")?;
    let len_prefix = prefix.len()?;
    let sp = PyList::empty(py);
    for f in partial.try_iter()? {
        let f = f?;
        if f.call_method1(intern!(py, "startswith"), (&prefix,))?
            .is_truthy()?
        {
            let sl = pyo3::types::PySlice::new(py, len_prefix as isize, isize::MAX, 1);
            sp.append(f.get_item(sl)?)?;
        }
    }
    Ok(sp.into_any())
}

/// `set_value(ret_d, field_obj.attribute or attr_name, value)` with the reference's reads.
fn store_loaded<'py>(
    py: Python<'py>,
    ret: &Bound<'py, PyAny>,
    attr_name: &Bound<'py, PyAny>,
    field_obj: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let attribute = field_obj.getattr(intern!(py, "attribute"))?;
    let key = if attribute.is_truthy()? {
        attribute
    } else {
        attr_name.clone()
    };
    py.import(intern!(py, "marshmallow.schema"))?
        .getattr(intern!(py, "set_value"))?
        .call1((ret, key, value))?;
    Ok(())
}

/// The rest of `Schema._deserialize` for one mapping after the plan went stale, with the
/// reference's exact reads: `pending` is the field whose `deserialize` just returned, then the
/// loop continues over the same mapping `d` (the fields' Python methods are called), followed
/// by the unknown-key handling (which re-reads `self.load_fields`).
#[allow(clippy::too_many_arguments)]
fn deserialize_resume<'py>(
    py: Python<'py>,
    plan: &SchemaPlan,
    store: &mut ErrorStore<'py>,
    cx: &ResumeCtx<'_, 'py>,
    ret: Bound<'py, PyAny>,
    d: &Bound<'py, PyAny>,
    consumed: Option<usize>,
    pending: Option<(&LoadEntry, Bound<'py, PyAny>)>,
    iter: Option<Bound<'py, pyo3::types::PyIterator>>,
) -> PyResult<Bound<'py, PyAny>> {
    stats::inc(&stats::PY_FALLBACK);
    let g = cx.g;
    let missing = g.missing.bind(py);
    if let Some((e, v)) = pending {
        if !v.is(missing) {
            store_loaded(py, &ret, e.attr_name.bind(py), e.fp.field.bind(py), &v)?;
        }
    }
    let ve = g.validation_error.bind(py);
    let iter = match iter {
        Some(it) => it,
        None => crate::ser::resume_items(py, d, consumed, plan.load_fields.len())?,
    };
    for item in iter {
        let item = item?;
        let (attr_name, field_obj) = item.extract::<(Bound<'py, PyAny>, Bound<'py, PyAny>)>()?;
        let dk = field_obj.getattr(intern!(py, "data_key"))?;
        let field_name = if dk.is_none() { attr_name.clone() } else { dk };
        let raw = cx
            .data
            .call_method1(intern!(py, "get"), (&field_name, missing))?;
        if raw.is(missing)
            && (cx.partial_true || (cx.partial_is_collection && cx.partial.contains(&attr_name)?))
        {
            continue;
        }
        let kw = PyDict::new(py);
        if cx.partial_is_collection {
            kw.set_item(
                intern!(py, "partial"),
                sub_partial(py, cx.partial, &attr_name)?,
            )?;
        } else if !cx.partial.is_none() {
            kw.set_item(intern!(py, "partial"), cx.partial)?;
        }
        // `_call_and_store(getter_func=getter, data=raw_value, field_name=..., index=...)`
        let r = field_obj
            .getattr(intern!(py, "deserialize"))?
            .call((&raw, &field_name, cx.data), Some(&kw));
        let value = match r {
            Ok(v) => v,
            Err(err) if err.is_instance(py, ve) => {
                let ev = err.value(py);
                let msgs = ev.getattr(intern!(py, "messages"))?;
                store.store(py, g, &msgs, &field_name, cx.index)?;
                let vd = ev.getattr(intern!(py, "valid_data"))?;
                if vd.is_truthy()? {
                    vd
                } else {
                    missing.clone()
                }
            }
            Err(err) => return Err(err),
        };
        if !value.is(missing) {
            store_loaded(py, &ret, &attr_name, &field_obj, &value)?;
        }
    }
    if py_ne(cx.unknown, g.exclude.bind(py))? {
        let fields = PySet::empty(py)?;
        let lf = cx.schema.getattr(intern!(py, "load_fields"))?;
        for item in lf.call_method0(intern!(py, "items"))?.try_iter()? {
            let item = item?;
            let (name, fo) = item.extract::<(Bound<'py, PyAny>, Bound<'py, PyAny>)>()?;
            let dk = fo.getattr(intern!(py, "data_key"))?;
            fields.add(if dk.is_none() { name } else { dk })?;
        }
        let data_set = py.get_type::<PySet>().call1((cx.data,))?;
        let diff = data_set.sub(&fields)?;
        for key in diff.try_iter()? {
            let key = key?;
            let value = cx.data.get_item(&key)?;
            if py_eq(cx.unknown, g.include.bind(py))? {
                setitem(&ret, &key, &value)?;
            } else if py_eq(cx.unknown, g.raise_.bind(py))? {
                let msg = cx
                    .schema
                    .getattr(intern!(py, "error_messages"))?
                    .get_item(intern!(py, "unknown"))?;
                store.store(py, g, PyList::new(py, [msg])?.as_any(), &key, cx.index)?;
            }
        }
    }
    Ok(ret)
}

/// `utils.set_value(dct, key, value)`.
fn set_value<'py>(
    py: Python<'py>,
    dct: &Bound<'py, PyAny>,
    target: &Target,
    value: &Bound<'py, PyAny>,
) -> PyResult<()> {
    match target {
        Target::Key(k) => setitem(dct, k.bind(py), value),
        Target::Generic(k) => {
            let k = k.bind(py);
            // `"." in key` on a non-str raises TypeError, as the reference would
            if k.contains(".")? {
                unreachable_generic(py, dct, k, value)
            } else {
                setitem(dct, k, value)
            }
        }
        Target::Dotted(full, parts) => {
            let mut cur = dct.clone();
            let mut key_repr = full.bind(py).clone();
            for (i, part) in parts.iter().enumerate() {
                let p = part.bind(py);
                if i + 1 == parts.len() {
                    return setitem(&cur, p, value);
                }
                let empty = PyDict::new(py);
                let target = if is_exact_dict(&cur) {
                    cur.cast::<PyDict>()
                        .map_err(PyErr::from)?
                        .as_any()
                        .call_method1(intern!(py, "setdefault"), (p, &empty))?
                } else {
                    cur.call_method1(intern!(py, "setdefault"), (p, &empty))?
                };
                if !is_dict(&target) {
                    let msg = format!(
                        "Cannot set {} in {} due to existing value: {}",
                        key_repr.str()?,
                        p.str()?,
                        target.str()?
                    );
                    return Err(PyValueError::new_err(msg));
                }
                // the remaining key for the recursive call
                let rest: Vec<String> = parts[i + 1..]
                    .iter()
                    .map(|x| x.bind(py).extract::<String>())
                    .collect::<PyResult<_>>()?;
                key_repr = PyString::new(py, &rest.join(".")).into_any();
                cur = target;
            }
            Ok(())
        }
    }
}

fn unreachable_generic<'py>(
    py: Python<'py>,
    dct: &Bound<'py, PyAny>,
    k: &Bound<'py, PyAny>,
    value: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let utils = py.import("marshmallow.utils")?;
    utils.getattr("set_value")?.call1((dct, k, value))?;
    Ok(())
}

/// `Schema._invoke_field_validators(error_store=, data=, many=)`.
#[allow(clippy::too_many_arguments)]
fn invoke_field_validators<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    store: &mut ErrorStore<'py>,
    data: &Bound<'py, PyAny>,
    many: bool,
) -> PyResult<()> {
    let hooks = &plan.hook_now(py, schema, H_VALIDATES)?;
    if is_empty_list(hooks) {
        return Ok(());
    }
    let missing = g.missing.bind(py);
    for entry in hooks.try_iter()? {
        let entry = entry?;
        let t: Vec<Bound<'py, PyAny>> = entry.try_iter()?.collect::<PyResult<_>>()?;
        if t.len() != 3 {
            return Err(PyValueError::new_err("hook entry must have 3 items"));
        }
        let attr_name = &t[0];
        let validator_kwargs = &t[2];
        let validator = schema.getattr(attr_name.cast::<PyString>().map_err(PyErr::from)?)?;
        let field_names = validator_kwargs.get_item("field_names")?;
        for field_name in field_names.try_iter()? {
            let field_name = field_name?;
            // `self.fields[...]` / `self.declared_fields` are read per field name.
            let fields = plan.attr_now(py, schema, intern!(py, "fields"), &plan.fields)?;
            let field_obj = match getitem_opt(&fields, &field_name)? {
                Some(f) => f,
                None => {
                    let declared = plan.attr_now(
                        py,
                        schema,
                        intern!(py, "declared_fields"),
                        &plan.declared_fields,
                    )?;
                    if declared.contains(&field_name)? {
                        continue;
                    }
                    let ke = PyKeyError::new_err((field_name.clone().unbind(),));
                    let msg = format!("\"{}\" field does not exist.", field_name.str()?);
                    return Err(raise_from(py, PyValueError::new_err(msg), ke));
                }
            };
            let dk = field_obj.getattr(intern!(py, "data_key"))?;
            let data_key = if dk.is_none() { field_name.clone() } else { dk };
            let attribute = field_obj.getattr(intern!(py, "attribute"))?;
            let lookup = if attribute.is_truthy()? {
                attribute
            } else {
                field_name.clone()
            };
            let mut validate_one =
                |item: &Bound<'py, PyAny>, index: Option<&Bound<'py, PyAny>>| -> PyResult<()> {
                    let value = match item.get_item(&lookup) {
                        Ok(v) => v,
                        Err(e) if e.is_instance_of::<PyKeyError>(py) => return Ok(()),
                        Err(e) => return Err(e),
                    };
                    let r = vcall(
                        &validator,
                        &[&value, &data_key],
                        Some(g.kw_data_key.bind(py)),
                    );
                    let validated = match r {
                        Ok(v) => v,
                        Err(e) => {
                            let inv = Fail::Py(e).catch(py, g)?;
                            store.store(py, g, &inv.messages(py)?, &data_key, index)?;
                            let vd = inv.valid_data(py)?;
                            if vd.is_truthy()? {
                                vd
                            } else {
                                missing.clone()
                            }
                        }
                    };
                    if validated.is(missing) {
                        item.call_method1(intern!(py, "pop"), (&field_name, py.None()))?;
                    }
                    Ok(())
                };
            if many {
                for (idx, item) in data.try_iter()?.enumerate() {
                    let item = item?;
                    let i = idx.into_pyobject(py)?.into_any();
                    let ie = plan.index_errors_now(py, schema)?;
                    validate_one(&item, if ie { Some(&i) } else { None })?;
                }
            } else {
                validate_one(data, None)?;
            }
        }
    }
    Ok(())
}

/// `Schema._invoke_schema_validators(...)`.
#[allow(clippy::too_many_arguments)]
fn invoke_schema_validators<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    store: &mut ErrorStore<'py>,
    hooks: &Bound<'py, PyAny>,
    pass_collection: bool,
    data: &Bound<'py, PyAny>,
    original_data: &Bound<'py, PyAny>,
    many: &Bound<'py, PyAny>,
    partial: &Bound<'py, PyAny>,
    unknown: &Bound<'py, PyAny>,
    field_errors: bool,
) -> PyResult<()> {
    let pc = PyBool::new(py, pass_collection).to_owned().into_any();
    let many_t = many.is_truthy()?;
    for entry in hooks.try_iter()? {
        let entry = entry?;
        let t: Vec<Bound<'py, PyAny>> = entry.try_iter()?.collect::<PyResult<_>>()?;
        if t.len() != 3 {
            return Err(PyValueError::new_err("hook entry must have 3 items"));
        }
        let (attr_name, hook_many, validator_kwargs) = (&t[0], &t[1], &t[2]);
        if py_ne(hook_many, &pc)? {
            continue;
        }
        let validator = schema.getattr(attr_name.cast::<PyString>().map_err(PyErr::from)?)?;
        if field_errors
            && validator_kwargs
                .get_item("skip_on_field_errors")?
                .is_truthy()?
        {
            continue;
        }
        let po = if is_exact_dict(validator_kwargs) {
            validator_kwargs
                .cast::<PyDict>()
                .map_err(PyErr::from)?
                .get_item("pass_original")?
        } else {
            Some(validator_kwargs.call_method1(intern!(py, "get"), ("pass_original", false))?)
        };
        let pass_original = match po {
            Some(v) => v.is_truthy()?,
            None => false,
        };
        if many_t && !pass_collection {
            let kw = PyDict::new(py);
            kw.set_item(intern!(py, "strict"), true)?;
            let z = g
                .builtin_zip
                .bind(py)
                .call((data, original_data), Some(&kw))?;
            for (idx, pair) in z.try_iter()?.enumerate() {
                let pair = pair?;
                let pt = pair.cast::<PyTuple>().map_err(PyErr::from)?;
                let i = idx.into_pyobject(py)?.into_any();
                run_validator(
                    py,
                    g,
                    schema,
                    plan,
                    store,
                    &validator,
                    &pt.get_item(0)?,
                    &pt.get_item(1)?,
                    many,
                    partial,
                    unknown,
                    pass_original,
                    Some(&i),
                )?;
            }
        } else {
            run_validator(
                py,
                g,
                schema,
                plan,
                store,
                &validator,
                data,
                original_data,
                many,
                partial,
                unknown,
                pass_original,
                None,
            )?;
        }
    }
    Ok(())
}

/// `Schema._run_validator(...)`.
#[allow(clippy::too_many_arguments)]
fn run_validator<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    store: &mut ErrorStore<'py>,
    validator: &Bound<'py, PyAny>,
    output: &Bound<'py, PyAny>,
    original: &Bound<'py, PyAny>,
    many: &Bound<'py, PyAny>,
    partial: &Bound<'py, PyAny>,
    unknown: &Bound<'py, PyAny>,
    pass_original: bool,
    index: Option<&Bound<'py, PyAny>>,
) -> PyResult<()> {
    let kwn = g.kw_partial_many_unknown.bind(py);
    let r = if pass_original {
        vcall(
            validator,
            &[output, original, partial, many, unknown],
            Some(kwn),
        )
    } else {
        vcall(validator, &[output, partial, many, unknown], Some(kwn))
    };
    if let Err(e) = r {
        let inv = Fail::Py(e).catch(py, g)?;
        let field_name = inv.field_name(py, g)?;
        let data_key = if py_eq(&field_name, g.schema_key.bind(py))? {
            g.schema_key.bind(py).clone()
        } else {
            let fields = plan.attr_now(py, schema, intern!(py, "fields"), &plan.fields)?;
            let mut field_obj = getitem_opt(&fields, &field_name)?;
            if field_obj.is_none() {
                let declared = plan.attr_now(
                    py,
                    schema,
                    intern!(py, "declared_fields"),
                    &plan.declared_fields,
                )?;
                if declared.contains(&field_name)? {
                    field_obj = Some(declared.get_item(&field_name)?);
                }
            }
            match field_obj {
                Some(f) if f.is_truthy()? => {
                    let dk = f.getattr(intern!(py, "data_key"))?;
                    if dk.is_none() {
                        field_name.clone()
                    } else {
                        dk
                    }
                }
                _ => field_name.clone(),
            }
        };
        store.store(py, g, &inv.messages(py)?, &data_key, index)?;
    }
    Ok(())
}

/// Native `Schema.validate` result: `{}` or `exc.messages`.
pub fn validate_impl<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    plan: &SchemaPlan,
    data: &Bound<'py, PyAny>,
    many: &Bound<'py, PyAny>,
    partial: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let none = py.None().into_bound(py);
    match do_load(
        py, g, schema, plan, data, many, partial, &none, false, false,
    ) {
        Ok(_) => Ok(PyDict::new(py).into_any()),
        Err(f) => {
            let inv = f.catch(py, g)?;
            inv.messages(py)
        }
    }
}
