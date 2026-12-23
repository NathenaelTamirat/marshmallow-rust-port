//! Error plumbing: native representation of a raised `ValidationError` (avoids building
//! exception objects when nothing can observe them) and `marshmallow.error_store` semantics
//! (`ErrorStore.store_error`, `copy_containers`, `merge_errors`) on Python objects.

use crate::globals::G;
use crate::pyutil::*;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

/// A `ValidationError` that is in flight inside the native engine.
pub enum Invalid {
    /// Built by native code: `ValidationError(messages_arg, valid_data=...)` where `messages`
    /// is already normalised (`[msg]` for str/bytes arguments).
    Native {
        messages: Obj,
        valid_data: Option<Obj>,
    },
    /// A real exception object (raised by user code or a Python-level method).
    Exc(Obj),
}

/// Result type of native field/schema operations.
pub enum Fail {
    Invalid(Invalid),
    Py(PyErr),
}

impl From<PyErr> for Fail {
    #[inline]
    fn from(e: PyErr) -> Self {
        Fail::Py(e)
    }
}

impl From<std::convert::Infallible> for Fail {
    fn from(e: std::convert::Infallible) -> Self {
        match e {}
    }
}

pub type FResult<T> = Result<T, Fail>;

impl Invalid {
    /// `ValidationError(message)` (message normalisation as in `ValidationError.__init__`).
    pub fn msg(py: Python<'_>, message: Bound<'_, PyAny>) -> PyResult<Invalid> {
        let messages = if is_str(&message) || is_bytes(&message) {
            PyList::new(py, [message])?.into_any().unbind()
        } else {
            message.unbind()
        };
        Ok(Invalid::Native {
            messages,
            valid_data: None,
        })
    }
    pub fn with(messages: Obj, valid_data: Option<Obj>) -> Invalid {
        Invalid::Native {
            messages,
            valid_data,
        }
    }
    pub fn messages<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Invalid::Native { messages, .. } => Ok(messages.bind(py).clone()),
            Invalid::Exc(e) => e.bind(py).getattr(pyo3::intern!(py, "messages")),
        }
    }
    /// `error.valid_data` (Python `None` when absent).
    pub fn valid_data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Invalid::Native { valid_data, .. } => Ok(match valid_data {
                Some(v) => v.bind(py).clone(),
                None => py.None().into_bound(py),
            }),
            Invalid::Exc(e) => e.bind(py).getattr(pyo3::intern!(py, "valid_data")),
        }
    }
    /// `error.kwargs` (None => empty).
    pub fn kwargs<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        match self {
            Invalid::Native { .. } => Ok(None),
            Invalid::Exc(e) => Ok(Some(e.bind(py).getattr(pyo3::intern!(py, "kwargs"))?)),
        }
    }
    pub fn field_name<'py>(&self, py: Python<'py>, g: &G) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Invalid::Native { .. } => Ok(g.schema_key.bind(py).clone()),
            Invalid::Exc(e) => e.bind(py).getattr(pyo3::intern!(py, "field_name")),
        }
    }
}

impl Fail {
    /// `except ValidationError as error:` — Ok(Invalid) when the failure is a ValidationError,
    /// Err(original) otherwise (propagates).
    #[inline]
    pub fn catch(self, py: Python<'_>, g: &G) -> Result<Invalid, PyErr> {
        match self {
            Fail::Invalid(i) => Ok(i),
            Fail::Py(e) => {
                if e.get_type(py)
                    .is_subclass(g.validation_error.bind(py))
                    .unwrap_or(false)
                {
                    Ok(Invalid::Exc(e.into_value(py).into_any()))
                } else {
                    Err(e)
                }
            }
        }
    }
}

/// Turn a Fail into the PyErr that the reference implementation would have raised.
pub fn materialize(py: Python<'_>, g: &G, f: Fail) -> PyErr {
    match f {
        Fail::Py(e) => e,
        Fail::Invalid(Invalid::Exc(e)) => PyErr::from_value(e.into_bound(py)),
        Fail::Invalid(Invalid::Native {
            messages,
            valid_data,
        }) => {
            let r = (|| -> PyResult<PyErr> {
                let cls = g.validation_error.bind(py);
                let exc = match valid_data {
                    None => call1(cls, messages.bind(py))?,
                    Some(v) => vcall(
                        cls,
                        &[messages.bind(py), v.bind(py)],
                        Some(g.kw_valid_data.bind(py)),
                    )?,
                };
                Ok(raise_instance(py, &exc))
            })();
            match r {
                Ok(e) | Err(e) => e,
            }
        }
    }
}

// ------------------------------------------------------------------ error store

/// `copy_containers(errors)`.
pub fn copy_containers<'py>(
    py: Python<'py>,
    errors: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if is_list(errors) {
        let out = PyList::empty(py);
        for v in errors.try_iter()? {
            out.append(copy_containers(py, &v?)?)?;
        }
        return Ok(out.into_any());
    }
    if is_dict(errors) {
        let out = PyDict::new(py);
        if is_exact_dict(errors) {
            let d = errors.cast::<PyDict>().map_err(PyErr::from)?;
            // Snapshot items first (dict iteration must not observe our own mutation).
            for (k, v) in d.iter() {
                out.set_item(k, copy_containers(py, &v)?)?;
            }
        } else {
            for item in errors
                .call_method0(pyo3::intern!(py, "items"))?
                .try_iter()?
            {
                let item = item?;
                let (k, v): (Bound<'py, PyAny>, Bound<'py, PyAny>) = item.extract()?;
                out.set_item(k, copy_containers(py, &v)?)?;
            }
        }
        return Ok(out.into_any());
    }
    Ok(errors.clone())
}

/// `merge_errors(errors1, errors2)` – identical mutation/ordering semantics.
pub fn merge_errors<'py>(
    py: Python<'py>,
    g: &G,
    e1: Bound<'py, PyAny>,
    e2: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    if !e1.is_truthy()? {
        return Ok(e2);
    }
    if !e2.is_truthy()? {
        return Ok(e1);
    }
    let schema = g.schema_key.bind(py);
    if is_list(&e1) {
        let l1 = e1.cast::<PyList>().map_err(PyErr::from)?;
        if is_list(&e2) {
            // errors1.extend(errors2)
            if is_exact_list(&e1) {
                for v in e2.try_iter()? {
                    l1.append(v?)?;
                }
            } else {
                e1.call_method1(pyo3::intern!(py, "extend"), (e2,))?;
            }
            return Ok(e1);
        }
        if is_dict(&e2) {
            let cur = dict_get(&e2, schema)?;
            let merged = merge_errors(py, g, e1, cur)?;
            setitem(&e2, schema, &merged)?;
            return Ok(e2);
        }
        if is_exact_list(&e1) {
            l1.append(e2)?;
        } else {
            e1.call_method1(pyo3::intern!(py, "append"), (e2,))?;
        }
        return Ok(e1);
    }
    if is_dict(&e1) {
        if is_dict(&e2) {
            let items: Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)> = if is_exact_dict(&e2) {
                e2.cast::<PyDict>().map_err(PyErr::from)?.iter().collect()
            } else {
                let mut v = Vec::new();
                for item in e2.call_method0(pyo3::intern!(py, "items"))?.try_iter()? {
                    v.push(item?.extract()?);
                }
                v
            };
            for (key, val) in items {
                if e1.contains(&key)? {
                    let cur = e1.get_item(&key)?;
                    let merged = merge_errors(py, g, cur, val)?;
                    setitem(&e1, &key, &merged)?;
                } else {
                    setitem(&e1, &key, &val)?;
                }
            }
            return Ok(e1);
        }
        let cur = dict_get(&e1, schema)?;
        let merged = merge_errors(py, g, cur, e2)?;
        setitem(&e1, schema, &merged)?;
        return Ok(e1);
    }
    if is_list(&e2) {
        let out = PyList::new(py, [e1])?;
        for v in e2.try_iter()? {
            out.append(v?)?;
        }
        return Ok(out.into_any());
    }
    if is_dict(&e2) {
        let cur = dict_get(&e2, schema)?;
        let merged = merge_errors(py, g, e1, cur)?;
        setitem(&e2, schema, &merged)?;
        return Ok(e2);
    }
    Ok(PyList::new(py, [e1, e2])?.into_any())
}

/// `d.get(key)` (None when absent).
fn dict_get<'py>(d: &Bound<'py, PyAny>, key: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if is_exact_dict(d) {
        let dd = d.cast::<PyDict>().map_err(PyErr::from)?;
        return Ok(dd
            .get_item(key)?
            .unwrap_or_else(|| d.py().None().into_bound(d.py())));
    }
    d.call_method1(pyo3::intern!(d.py(), "get"), (key,))
}

/// `marshmallow.error_store.ErrorStore`.
pub struct ErrorStore<'py> {
    pub errors: Option<Bound<'py, PyAny>>, // None == initial `{}`
}

impl<'py> ErrorStore<'py> {
    pub fn new() -> Self {
        ErrorStore { errors: None }
    }

    /// `store_error(messages, field_name=SCHEMA, index=None)`.
    pub fn store(
        &mut self,
        py: Python<'py>,
        g: &G,
        messages: &Bound<'py, PyAny>,
        field_name: &Bound<'py, PyAny>,
        index: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<()> {
        let mut messages = copy_containers(py, messages)?;
        if py_ne(field_name, g.schema_key.bind(py))? || !is_dict(&messages) {
            let d = PyDict::new(py);
            d.set_item(field_name, messages)?;
            messages = d.into_any();
        }
        if let Some(i) = index {
            let d = PyDict::new(py);
            d.set_item(i, messages)?;
            messages = d.into_any();
        }
        self.errors = Some(match self.errors.take() {
            Some(cur) => merge_errors(py, g, cur, messages)?,
            // merge_errors({}, messages) returns `messages` itself.
            None => messages,
        });
        Ok(())
    }

    /// `error_store.errors` (materialising the initial empty dict).
    pub fn errors(&self, py: Python<'py>) -> Bound<'py, PyAny> {
        match &self.errors {
            Some(e) => e.clone(),
            None => PyDict::new(py).into_any(),
        }
    }

    /// `bool(error_store.errors)`.
    pub fn truthy(&self) -> PyResult<bool> {
        match &self.errors {
            Some(e) => e.is_truthy(),
            None => Ok(false),
        }
    }
}
