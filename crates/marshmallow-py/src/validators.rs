//! Native execution of the built-in `marshmallow.validate` validators.
//!
//! A validator runs natively only if its class is exactly one of the built-in classes and
//! that class's `__call__` / `_format_error` are the original function objects; every other
//! callable is invoked through Python. Error messages are produced by calling Python
//! `str.format` on the same template with the same keyword arguments as `_format_error`.

use crate::fail::{FResult, Fail, Invalid};
use crate::gat;
use crate::globals::G;
use crate::plan::{validator_class_attrs, Trace};
use crate::pyutil::*;
use crate::stats;
use crate::watch;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString};
use pyo3::{intern, PyTraverseError, PyVisit};

pub enum VPlan {
    Range {
        min: Option<Obj>,
        max: Option<Obj>,
        min_inclusive: bool,
        max_inclusive: bool,
        error: Obj,
        message_min: Obj,
        message_max: Obj,
        message_all: Obj,
    },
    Length {
        min: Option<Obj>,
        max: Option<Obj>,
        equal: Option<Obj>,
        error: Obj,
        message_min: Obj,
        message_max: Obj,
        message_all: Obj,
        message_equal: Obj,
    },
    Equal {
        comparable: Obj,
        error: Obj,
    },
    Regexp {
        regex: Obj,
        match_fn: Obj,
        error: Obj,
    },
    Predicate {
        method: Obj,
        kwargs: Obj,
        error: Obj,
    },
    NoneOf {
        iterable: Obj,
        values_text: Obj,
        error: Obj,
    },
    OneOf {
        choices: Obj,
        choices_text: Obj,
        labels_text: Obj,
        error: Obj,
    },
    ContainsOnly {
        choices: Obj,
        choices_text: Obj,
        labels_text: Obj,
        error: Obj,
    },
    ContainsNoneOf {
        iterable: Obj,
        values_text: Obj,
        error: Obj,
    },
    Url {
        relative: bool,
        absolute: bool,
        require_tld: bool,
        schemes: Obj,
        error: Obj,
        obj: Obj,
    },
    Email {
        error: Obj,
        obj: Obj,
    },
    And {
        validators: Vec<(Obj, VPlan)>,
    },
    Py(Obj),
}

impl Trace for VPlan {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            VPlan::Range {
                min,
                max,
                error,
                message_min,
                message_max,
                message_all,
                ..
            } => {
                min.trace(v)?;
                max.trace(v)?;
                error.trace(v)?;
                message_min.trace(v)?;
                message_max.trace(v)?;
                message_all.trace(v)
            }
            VPlan::Length {
                min,
                max,
                equal,
                error,
                message_min,
                message_max,
                message_all,
                message_equal,
            } => {
                min.trace(v)?;
                max.trace(v)?;
                equal.trace(v)?;
                error.trace(v)?;
                message_min.trace(v)?;
                message_max.trace(v)?;
                message_all.trace(v)?;
                message_equal.trace(v)
            }
            VPlan::Equal { comparable, error } => {
                comparable.trace(v)?;
                error.trace(v)
            }
            VPlan::Regexp {
                regex,
                match_fn,
                error,
            } => {
                regex.trace(v)?;
                match_fn.trace(v)?;
                error.trace(v)
            }
            VPlan::Predicate {
                method,
                kwargs,
                error,
            } => {
                method.trace(v)?;
                kwargs.trace(v)?;
                error.trace(v)
            }
            VPlan::NoneOf {
                iterable,
                values_text,
                error,
            }
            | VPlan::ContainsNoneOf {
                iterable,
                values_text,
                error,
            } => {
                iterable.trace(v)?;
                values_text.trace(v)?;
                error.trace(v)
            }
            VPlan::OneOf {
                choices,
                choices_text,
                labels_text,
                error,
            }
            | VPlan::ContainsOnly {
                choices,
                choices_text,
                labels_text,
                error,
            } => {
                choices.trace(v)?;
                choices_text.trace(v)?;
                labels_text.trace(v)?;
                error.trace(v)
            }
            VPlan::Url {
                schemes,
                error,
                obj,
                ..
            } => {
                schemes.trace(v)?;
                error.trace(v)?;
                obj.trace(v)
            }
            VPlan::Email { error, obj } => {
                error.trace(v)?;
                obj.trace(v)
            }
            VPlan::And { validators } => {
                for (o, p) in validators {
                    o.trace(v)?;
                    p.trace(v)?;
                }
                Ok(())
            }
            VPlan::Py(o) => o.trace(v),
        }
    }
}

fn opt(o: Bound<'_, PyAny>) -> Option<Obj> {
    if o.is_none() {
        None
    } else {
        Some(o.unbind())
    }
}

fn ga<'py>(o: &Bound<'py, PyAny>, n: &'static str) -> PyResult<Bound<'py, PyAny>> {
    o.getattr(istr(o.py(), n))
}

fn class_ok(
    py: Python<'_>,
    ty: &Bound<'_, PyAny>,
    call: &Obj,
    fmt: Option<&Obj>,
) -> PyResult<bool> {
    let (c, f) = validator_class_attrs(py, ty)?;
    let call_ok = c == call.as_ptr() as usize;
    let fmt_ok = match fmt {
        None => true,
        Some(fm) => f == fm.as_ptr() as usize,
    };
    Ok(call_ok && fmt_ok)
}

/// Compile one validator object.
pub fn compile_validator(py: Python<'_>, g: &G, v: &Bound<'_, PyAny>) -> PyResult<VPlan> {
    let ty = v.get_type().into_any();
    let tp = ty.as_ptr();
    let is = |c: &Obj| tp == c.as_ptr();
    // Instance attributes may shadow `__call__`? No: special-method lookup uses the type.
    // But `_format_error` is looked up on the instance.
    let inst_shadows_fmt = match generic_getattr_opt(v, intern!(py, "__dict__"))? {
        Some(d) if is_dict(&d) => {
            watch::watch_shared(&d);
            d.cast::<PyDict>()
                .map_err(PyErr::from)?
                .contains(intern!(py, "_format_error"))?
        }
        _ => false,
    };
    if inst_shadows_fmt {
        return Ok(VPlan::Py(v.clone().unbind()));
    }
    let plan = if is(&g.v_range) && class_ok(py, &ty, &g.v_range_call, Some(&g.v_range_fmt))? {
        VPlan::Range {
            min: opt(gat!(v, "min")?),
            max: opt(gat!(v, "max")?),
            min_inclusive: gat!(v, "min_inclusive")?.is_truthy()?,
            max_inclusive: gat!(v, "max_inclusive")?.is_truthy()?,
            error: gat!(v, "error")?.unbind(),
            message_min: gat!(v, "message_min")?.unbind(),
            message_max: gat!(v, "message_max")?.unbind(),
            message_all: gat!(v, "message_all")?.unbind(),
        }
    } else if is(&g.v_length) && class_ok(py, &ty, &g.v_length_call, Some(&g.v_length_fmt))? {
        VPlan::Length {
            min: opt(gat!(v, "min")?),
            max: opt(gat!(v, "max")?),
            equal: opt(gat!(v, "equal")?),
            error: gat!(v, "error")?.unbind(),
            message_min: gat!(v, "message_min")?.unbind(),
            message_max: gat!(v, "message_max")?.unbind(),
            message_all: gat!(v, "message_all")?.unbind(),
            message_equal: gat!(v, "message_equal")?.unbind(),
        }
    } else if is(&g.v_equal) && class_ok(py, &ty, &g.v_equal_call, Some(&g.v_equal_fmt))? {
        VPlan::Equal {
            comparable: gat!(v, "comparable")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_regexp) && class_ok(py, &ty, &g.v_regexp_call, Some(&g.v_regexp_fmt))? {
        let regex = gat!(v, "regex")?;
        let match_fn = gat!(&regex, "match")?;
        VPlan::Regexp {
            regex: regex.unbind(),
            match_fn: match_fn.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_predicate)
        && class_ok(py, &ty, &g.v_predicate_call, Some(&g.v_predicate_fmt))?
    {
        VPlan::Predicate {
            method: gat!(v, "method")?.unbind(),
            kwargs: gat!(v, "kwargs")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_noneof) && class_ok(py, &ty, &g.v_noneof_call, Some(&g.v_noneof_fmt))? {
        VPlan::NoneOf {
            iterable: gat!(v, "iterable")?.unbind(),
            values_text: gat!(v, "values_text")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_oneof) && class_ok(py, &ty, &g.v_oneof_call, Some(&g.v_oneof_fmt))? {
        VPlan::OneOf {
            choices: gat!(v, "choices")?.unbind(),
            choices_text: gat!(v, "choices_text")?.unbind(),
            labels_text: gat!(v, "labels_text")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_containsonly)
        && class_ok(py, &ty, &g.v_containsonly_call, Some(&g.v_containsonly_fmt))?
        && class_ok(
            py,
            g.v_oneof.bind(py),
            &g.v_oneof_call,
            Some(&g.v_oneof_fmt),
        )?
    {
        VPlan::ContainsOnly {
            choices: gat!(v, "choices")?.unbind(),
            choices_text: gat!(v, "choices_text")?.unbind(),
            labels_text: gat!(v, "labels_text")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_containsnoneof)
        && class_ok(
            py,
            &ty,
            &g.v_containsnoneof_call,
            Some(&g.v_containsnoneof_fmt),
        )?
        && class_ok(
            py,
            g.v_noneof.bind(py),
            &g.v_noneof_call,
            Some(&g.v_noneof_fmt),
        )?
    {
        VPlan::ContainsNoneOf {
            iterable: gat!(v, "iterable")?.unbind(),
            values_text: gat!(v, "values_text")?.unbind(),
            error: gat!(v, "error")?.unbind(),
        }
    } else if is(&g.v_url)
        && class_ok(py, &ty, &g.v_url_call, Some(&g.v_url_fmt))?
        && gat!(v, "_regex")?.is(g.v_url_regex.bind(py))
    {
        VPlan::Url {
            relative: gat!(v, "relative")?.is_truthy()?,
            absolute: gat!(v, "absolute")?.is_truthy()?,
            require_tld: gat!(v, "require_tld")?.is_truthy()?,
            schemes: gat!(v, "schemes")?.unbind(),
            error: gat!(v, "error")?.unbind(),
            obj: v.clone().unbind(),
        }
    } else if is(&g.v_email)
        && class_ok(py, &ty, &g.v_email_call, Some(&g.v_email_fmt))?
        && email_attrs_ok(py, v)?
    {
        VPlan::Email {
            error: gat!(v, "error")?.unbind(),
            obj: v.clone().unbind(),
        }
    } else if is(&g.v_and) && class_ok(py, &ty, &g.v_and_call, None)? {
        let vs = gat!(v, "validators")?;
        let mut out = Vec::new();
        for x in vs.try_iter()? {
            let x = x?;
            let p = compile_validator(py, g, &x)?;
            out.push((x.unbind(), p));
        }
        VPlan::And { validators: out }
    } else {
        VPlan::Py(v.clone().unbind())
    };
    Ok(plan)
}

fn email_attrs_ok(py: Python<'_>, v: &Bound<'_, PyAny>) -> PyResult<bool> {
    // USER_REGEX / DOMAIN_REGEX / DOMAIN_WHITELIST must be the class originals.
    let cls = py.import("marshmallow.validate")?.getattr("Email")?;
    for n in ["USER_REGEX", "DOMAIN_REGEX"] {
        if !ga(v, n)?.is(&ga(&cls, n)?) {
            return Ok(false);
        }
    }
    let wl = gat!(v, "DOMAIN_WHITELIST")?;
    if !wl.is(&gat!(&cls, "DOMAIN_WHITELIST")?) {
        return Ok(false);
    }
    // the original is ("localhost",); a monkeypatched class attribute disables the fast path
    let ok: Option<Vec<String>> = wl.extract().ok();
    Ok(matches!(ok.as_deref(), Some([s]) if s == "localhost"))
}

/// `template.format(**kwargs)` — skips the call when `template` is an exact str without
/// any braces (the result would be an equal string).
fn fmt<'py>(
    py: Python<'py>,
    template: &Bound<'py, PyAny>,
    kw: &[(&Bound<'py, PyString>, &Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyAny>> {
    if is_exact_str(template) {
        let s = template.cast::<PyString>().map_err(PyErr::from)?;
        if let Ok(t) = s.to_str() {
            if !t.contains('{') && !t.contains('}') {
                return Ok(template.clone());
            }
        }
    }
    let d = PyDict::new(py);
    for (k, v) in kw {
        d.set_item(*k, *v)?;
    }
    template.getattr(intern!(py, "format"))?.call((), Some(&d))
}

fn invalid(py: Python<'_>, msg: Bound<'_, PyAny>) -> Fail {
    match Invalid::msg(py, msg) {
        Ok(i) => Fail::Invalid(i),
        Err(e) => Fail::Py(e),
    }
}

fn or_tpl<'py>(
    error: &'py Bound<'py, PyAny>,
    message: &'py Bound<'py, PyAny>,
) -> PyResult<&'py Bound<'py, PyAny>> {
    Ok(if error.is_truthy()? { error } else { message })
}

/// Run a compiled validator on `value` (`validator(value)`; return value ignored).
pub fn run<'py>(py: Python<'py>, g: &G, p: &VPlan, value: &Bound<'py, PyAny>) -> FResult<()> {
    match p {
        VPlan::Py(v) => {
            stats::inc(&stats::PY_VALIDATOR_CALLS);
            call1(v.bind(py), value)?;
            Ok(())
        }
        VPlan::Range {
            min,
            max,
            min_inclusive,
            max_inclusive,
            error,
            message_min,
            message_max,
            message_all,
        } => {
            let k_in = intern!(py, "input");
            let k_min = intern!(py, "min");
            let k_max = intern!(py, "max");
            let none = py.None().into_bound(py);
            let minb = min.as_ref().map(|m| m.bind(py).clone());
            let maxb = max.as_ref().map(|m| m.bind(py).clone());
            if let Some(mn) = &minb {
                let bad = if *min_inclusive {
                    value.lt(mn)?
                } else {
                    value.le(mn)?
                };
                if bad {
                    let message = if maxb.is_none() {
                        message_min.bind(py)
                    } else {
                        message_all.bind(py)
                    };
                    let e = error.bind(py);
                    let t = or_tpl(e, message)?;
                    let m = fmt(
                        py,
                        t,
                        &[
                            (k_in, value),
                            (k_min, mn),
                            (k_max, maxb.as_ref().unwrap_or(&none)),
                        ],
                    )?;
                    return Err(invalid(py, m));
                }
            }
            if let Some(mx) = &maxb {
                let bad = if *max_inclusive {
                    value.gt(mx)?
                } else {
                    value.ge(mx)?
                };
                if bad {
                    let message = if minb.is_none() {
                        message_max.bind(py)
                    } else {
                        message_all.bind(py)
                    };
                    let e = error.bind(py);
                    let t = or_tpl(e, message)?;
                    let m = fmt(
                        py,
                        t,
                        &[
                            (k_in, value),
                            (k_min, minb.as_ref().unwrap_or(&none)),
                            (k_max, mx),
                        ],
                    )?;
                    return Err(invalid(py, m));
                }
            }
            Ok(())
        }
        VPlan::Length {
            min,
            max,
            equal,
            error,
            message_min,
            message_max,
            message_all,
            message_equal,
        } => {
            let length = value.len()?;
            let lobj = length.into_pyobject(py)?.into_any();
            let none = py.None().into_bound(py);
            let minb = min.as_ref().map(|m| m.bind(py).clone());
            let maxb = max.as_ref().map(|m| m.bind(py).clone());
            let eqb = equal.as_ref().map(|m| m.bind(py).clone());
            let k_in = intern!(py, "input");
            let k_min = intern!(py, "min");
            let k_max = intern!(py, "max");
            let k_eq = intern!(py, "equal");
            let mk = |message: &Bound<'py, PyAny>| -> FResult<()> {
                let e = error.bind(py);
                let t = or_tpl(e, message)?;
                let m = fmt(
                    py,
                    t,
                    &[
                        (k_in, value),
                        (k_min, minb.as_ref().unwrap_or(&none)),
                        (k_max, maxb.as_ref().unwrap_or(&none)),
                        (k_eq, eqb.as_ref().unwrap_or(&none)),
                    ],
                )?;
                Err(invalid(py, m))
            };
            if let Some(eq) = &eqb {
                if lobj.ne(eq)? {
                    return mk(message_equal.bind(py));
                }
                return Ok(());
            }
            if let Some(mn) = &minb {
                if lobj.lt(mn)? {
                    return mk(if maxb.is_none() {
                        message_min.bind(py)
                    } else {
                        message_all.bind(py)
                    });
                }
            }
            if let Some(mx) = &maxb {
                if lobj.gt(mx)? {
                    return mk(if minb.is_none() {
                        message_max.bind(py)
                    } else {
                        message_all.bind(py)
                    });
                }
            }
            Ok(())
        }
        VPlan::Equal { comparable, error } => {
            let c = comparable.bind(py);
            if value.ne(c)? {
                let m = fmt(
                    py,
                    error.bind(py),
                    &[(intern!(py, "input"), value), (intern!(py, "other"), c)],
                )?;
                return Err(invalid(py, m));
            }
            Ok(())
        }
        VPlan::Regexp {
            regex,
            match_fn,
            error,
        } => {
            let r = call1(match_fn.bind(py), value)?;
            if r.is_none() {
                let pat = regex.bind(py).getattr(intern!(py, "pattern"))?;
                let m = fmt(
                    py,
                    error.bind(py),
                    &[(intern!(py, "input"), value), (intern!(py, "regex"), &pat)],
                )?;
                return Err(invalid(py, m));
            }
            Ok(())
        }
        VPlan::Predicate {
            method,
            kwargs,
            error,
        } => {
            let m = getattr_any(value, method.bind(py))?;
            let kw = kwargs.bind(py);
            let r = if is_dict(kw) && kw.len()? == 0 {
                call0(&m)?
            } else {
                m.call((), Some(kw.cast::<PyDict>().map_err(PyErr::from)?))?
            };
            if !r.is_truthy()? {
                let msg = fmt(
                    py,
                    error.bind(py),
                    &[
                        (intern!(py, "input"), value),
                        (intern!(py, "method"), method.bind(py)),
                    ],
                )?;
                return Err(invalid(py, msg));
            }
            Ok(())
        }
        VPlan::NoneOf {
            iterable,
            values_text,
            error,
        } => {
            // try: if value in iterable: raise VE(fmt) / except TypeError: pass
            match iterable.bind(py).contains(value) {
                Ok(true) => match fmt(
                    py,
                    error.bind(py),
                    &[
                        (intern!(py, "input"), value),
                        (intern!(py, "values"), values_text.bind(py)),
                    ],
                ) {
                    Ok(m) => Err(invalid(py, m)),
                    Err(e) if e.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => Ok(()),
                    Err(e) => Err(e.into()),
                },
                Ok(false) => Ok(()),
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
        VPlan::OneOf {
            choices,
            choices_text,
            labels_text,
            error,
        } => {
            let f = || {
                fmt(
                    py,
                    error.bind(py),
                    &[
                        (intern!(py, "input"), value),
                        (intern!(py, "choices"), choices_text.bind(py)),
                        (intern!(py, "labels"), labels_text.bind(py)),
                    ],
                )
            };
            match choices.bind(py).contains(value) {
                Ok(true) => Ok(()),
                Ok(false) => match f() {
                    Ok(m) => Err(invalid(py, m)),
                    Err(e) if e.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => {
                        // `except TypeError as error: raise ValidationError(fmt) from error`
                        let m = f().map_err(|e2| chain_context(py, e2, &e))?;
                        Err(invalid(py, m))
                    }
                    Err(e) => Err(e.into()),
                },
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyTypeError>(py) => {
                    let m = f().map_err(|e2| chain_context(py, e2, &e))?;
                    Err(invalid(py, m))
                }
                Err(e) => Err(e.into()),
            }
        }
        VPlan::ContainsOnly {
            choices,
            choices_text,
            labels_text,
            error,
        } => {
            let ch = choices.bind(py);
            for val in value.try_iter()? {
                let val = val?;
                if !ch.contains(&val)? {
                    let text = join_str(py, value)?;
                    let m = fmt(
                        py,
                        error.bind(py),
                        &[
                            (intern!(py, "input"), &text),
                            (intern!(py, "choices"), choices_text.bind(py)),
                            (intern!(py, "labels"), labels_text.bind(py)),
                        ],
                    )?;
                    return Err(invalid(py, m));
                }
            }
            Ok(())
        }
        VPlan::ContainsNoneOf {
            iterable,
            values_text,
            error,
        } => {
            let it = iterable.bind(py);
            for val in value.try_iter()? {
                let val = val?;
                if it.contains(&val)? {
                    let text = join_str(py, value)?;
                    let m = fmt(
                        py,
                        error.bind(py),
                        &[
                            (intern!(py, "input"), &text),
                            (intern!(py, "values"), values_text.bind(py)),
                        ],
                    )?;
                    return Err(invalid(py, m));
                }
            }
            Ok(())
        }
        VPlan::Url {
            relative,
            absolute,
            require_tld,
            schemes,
            error,
            obj,
        } => {
            let ascii = if is_exact_str(value) {
                let s = value.cast::<PyString>().map_err(PyErr::from)?;
                s.to_str().ok().filter(|t| t.is_ascii())
            } else {
                None
            };
            let Some(text) = ascii else {
                stats::inc(&stats::PY_VALIDATOR_CALLS);
                call1(obj.bind(py), value)?;
                return Ok(());
            };
            // message = self._format_error(value) is computed eagerly by URL.__call__.
            let message = fmt(py, error.bind(py), &[(intern!(py, "input"), value)])?;
            if text.is_empty() {
                return Err(invalid(py, message));
            }
            let mut scheme_buf = String::new();
            if let Some((head, _)) = text.split_once("://") {
                scheme_buf = head.to_ascii_lowercase();
                if !schemes.bind(py).contains(PyString::new(py, &scheme_buf))? {
                    return Err(invalid(py, message));
                }
            }
            let sl: [&str; 1] = [scheme_buf.as_str()];
            if marshmallow_core::validate::url_is_valid(
                text,
                *relative,
                *absolute,
                &sl,
                *require_tld,
            ) {
                Ok(())
            } else {
                Err(invalid(py, message))
            }
        }
        VPlan::Email { error, obj } => {
            let ascii = if is_exact_str(value) {
                let s = value.cast::<PyString>().map_err(PyErr::from)?;
                s.to_str().ok().filter(|t| t.is_ascii())
            } else {
                None
            };
            let Some(text) = ascii else {
                stats::inc(&stats::PY_VALIDATOR_CALLS);
                call1(obj.bind(py), value)?;
                return Ok(());
            };
            let message = fmt(py, error.bind(py), &[(intern!(py, "input"), value)])?;
            if marshmallow_core::validate::email_is_valid(text) {
                Ok(())
            } else {
                Err(invalid(py, message))
            }
        }
        VPlan::And { validators } => {
            let items: Vec<(&Obj, &VPlan)> = validators.iter().map(|(o, p)| (o, p)).collect();
            run_and(
                py,
                g,
                items
                    .into_iter()
                    .map(|(o, p)| (o.bind(py).clone(), Some(p)))
                    .collect(),
                value,
            )
        }
    }
}

/// `", ".join(str(val) for val in value)`.
fn join_str<'py>(py: Python<'py>, value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let parts = PyList::empty(py);
    for v in value.try_iter()? {
        parts.append(py_str(&v?)?)?;
    }
    PyString::new(py, ", ").call_method1(intern!(py, "join"), (parts,))
}

/// `And(*validators)(value)` semantics over a snapshot of validators.
pub fn run_and<'py>(
    py: Python<'py>,
    g: &G,
    validators: Vec<(Bound<'py, PyAny>, Option<&VPlan>)>,
    value: &Bound<'py, PyAny>,
) -> FResult<()> {
    let mut errors: Option<Bound<'py, PyList>> = None;
    let mut kwargs: Option<Bound<'py, PyDict>> = None;
    for (v, p) in validators {
        let r = match p {
            Some(p) => run(py, g, p, value),
            None => {
                stats::inc(&stats::PY_VALIDATOR_CALLS);
                call1(&v, value).map(|_| ()).map_err(Fail::Py)
            }
        };
        if let Err(f) = r {
            let inv = f.catch(py, g).map_err(Fail::Py)?;
            if let Some(kw) = inv.kwargs(py)? {
                let d = kwargs.get_or_insert_with(|| PyDict::new(py));
                d.call_method1(intern!(py, "update"), (kw,))?;
            }
            let msgs = inv.messages(py)?;
            let errs = errors.get_or_insert_with(|| PyList::empty(py));
            if is_dict(&msgs) {
                errs.append(msgs)?;
            } else if is_exact_list(&msgs) {
                for m in msgs.cast::<PyList>().map_err(PyErr::from)?.iter() {
                    errs.append(m)?;
                }
            } else {
                errs.call_method1(intern!(py, "extend"), (msgs,))?;
            }
        }
    }
    if let Some(errs) = errors {
        if !errs.is_empty() {
            if let Some(kw) = kwargs {
                if !kw.is_empty() {
                    let exc = g.validation_error.bind(py).call((errs,), Some(&kw))?;
                    return Err(Fail::Py(raise_instance(py, &exc)));
                }
            }
            return Err(Fail::Invalid(Invalid::with(errs.into_any().unbind(), None)));
        }
    }
    Ok(())
}
