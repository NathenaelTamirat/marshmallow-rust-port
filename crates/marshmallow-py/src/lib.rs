//! `marshmallow._native`: native execution engine for `Schema.dump` / `Schema.load` /
//! `Schema.validate`. The Python package calls into this module from the corresponding
//! Schema methods; whenever a schema (or part of it) customises behaviour that the engine
//! does not reproduce natively, the module returns the FALLBACK sentinel (or calls back
//! into the Python method for that part) so the original Python code runs.
//!
//! The engine is compiled only where it is sound (`cfg(ma_native)`, decided by `build.rs`:
//! GIL-enabled CPython >= 3.12). On every other interpreter (CPython 3.11, free-threaded
//! builds, PyPy) the module is a stub exposing `AVAILABLE = False` and
//! `UNAVAILABLE_REASON`, and the package runs its pure-Python implementation. See
//! `VERSIONS.md`.

#[cfg(ma_native)]
mod de;
#[cfg(ma_native)]
mod engine;
#[cfg(ma_native)]
mod fail;
#[cfg(ma_native)]
mod globals;
#[cfg(ma_native)]
mod leaf;
#[cfg(ma_native)]
mod loops;
#[cfg(ma_native)]
mod plan;
#[cfg(ma_native)]
mod pyutil;
#[cfg(ma_native)]
mod ser;
#[cfg(ma_native)]
mod stats;
#[cfg(ma_native)]
mod validators;
#[cfg(ma_native)]
mod watch;

use pyo3::prelude::*;

#[cfg(ma_native)]
mod api {
    use crate::{de, fail, ser};
    use crate::{engine, globals, leaf, plan, stats, watch};
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::prelude::*;
    use pyo3::types::PyDict;

    fn gl(py: Python<'_>) -> PyResult<&'static globals::G> {
        globals::g(py)
            .ok_or_else(|| PyRuntimeError::new_err("marshmallow._native is not initialised"))
    }

    /// Called once from `marshmallow/__init__.py` with a dict of the package modules.
    /// Returns the FALLBACK sentinel.
    #[pyfunction]
    fn _init<'py>(py: Python<'py>, modules: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        if globals::g(py).is_none() {
            if std::env::var_os("MARSHMALLOW_NATIVE_EAGER").is_some_and(|v| v == "1") {
                engine::EAGER.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            watch::init_watcher(py)?;
            // Release cached plans at the start of every full collection (see engine.rs).
            let cb = wrap_pyfunction!(_gc_callback, py)?;
            py.import("gc")?
                .getattr("callbacks")?
                .call_method1("append", (cb,))?;
            let g = globals::build(py, modules)?;
            let _ = globals::GLOBALS.set(py, g);
            leaf::init_std(py, gl(py)?)?;
        }
        Ok(gl(py)?.fallback.bind(py).clone())
    }

    /// `gc.callbacks` hook: release cached plans before a collection (see engine.rs), so
    /// schemas that are only referenced by their cached plans are collected.
    #[pyfunction]
    fn _gc_callback(
        py: Python<'_>,
        phase: &Bound<'_, PyAny>,
        info: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        if phase.extract::<&str>()? == "start" {
            let gen: i64 = info.get_item("generation")?.extract()?;
            engine::gc_start(py, gen);
        }
        Ok(())
    }

    /// Body of `Schema.dump(obj, many=many)`; returns FALLBACK if the schema needs Python.
    #[pyfunction]
    #[pyo3(signature = (schema, obj, many=None))]
    fn dump<'py>(
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        obj: &Bound<'py, PyAny>,
        many: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let g = gl(py)?;
        let Some(plan) = engine::entry_plan(py, g, schema, engine::EntryPoint::Dump)? else {
            return Ok(g.fallback.bind(py).clone());
        };
        let pl = &plan.get().plan;
        if !pl.dump_ok {
            stats::inc(&stats::PY_FALLBACK);
            return Ok(g.fallback.bind(py).clone());
        }
        stats::inc(&stats::NATIVE_DUMPS);
        ser::dump_impl(py, g, schema, pl, obj, many)
    }

    /// Body of `Schema._do_load(...)`; returns FALLBACK if the schema needs Python.
    #[pyfunction]
    #[pyo3(signature = (schema, data, many=None, partial=None, unknown=None, postprocess=true))]
    fn do_load<'py>(
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        data: &Bound<'py, PyAny>,
        many: Option<&Bound<'py, PyAny>>,
        partial: Option<&Bound<'py, PyAny>>,
        unknown: Option<&Bound<'py, PyAny>>,
        postprocess: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let g = gl(py)?;
        let Some(plan) = engine::entry_plan(py, g, schema, engine::EntryPoint::DoLoad)? else {
            return Ok(g.fallback.bind(py).clone());
        };
        let pl = &plan.get().plan;
        if !pl.do_load_ok {
            stats::inc(&stats::PY_FALLBACK);
            return Ok(g.fallback.bind(py).clone());
        }
        stats::inc(&stats::NATIVE_LOADS);
        let none = py.None().into_bound(py);
        let many = many.unwrap_or(&none);
        let partial = partial.unwrap_or(&none);
        let unknown = unknown.unwrap_or(&none);
        de::do_load(
            py,
            g,
            schema,
            pl,
            data,
            many,
            partial,
            unknown,
            postprocess,
            true,
        )
        .map_err(|f| fail::materialize(py, g, f))
    }

    /// Body of `Schema.load(...)` when `_do_load` is the base method.
    #[pyfunction]
    #[pyo3(signature = (schema, data, many=None, partial=None, unknown=None))]
    fn load<'py>(
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        data: &Bound<'py, PyAny>,
        many: Option<&Bound<'py, PyAny>>,
        partial: Option<&Bound<'py, PyAny>>,
        unknown: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let g = gl(py)?;
        let Some(plan) = engine::entry_plan(py, g, schema, engine::EntryPoint::LoadOrValidate)?
        else {
            return Ok(g.fallback.bind(py).clone());
        };
        let pl = &plan.get().plan;
        if !pl.validate_ok {
            stats::inc(&stats::PY_FALLBACK);
            return Ok(g.fallback.bind(py).clone());
        }
        stats::inc(&stats::NATIVE_LOADS);
        let none = py.None().into_bound(py);
        de::do_load(
            py,
            g,
            schema,
            pl,
            data,
            many.unwrap_or(&none),
            partial.unwrap_or(&none),
            unknown.unwrap_or(&none),
            true,
            true,
        )
        .map_err(|f| fail::materialize(py, g, f))
    }

    /// Body of `Schema.validate(data, many=, partial=)`; FALLBACK unless `_do_load` is the base.
    #[pyfunction]
    #[pyo3(signature = (schema, data, many=None, partial=None))]
    fn validate<'py>(
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        data: &Bound<'py, PyAny>,
        many: Option<&Bound<'py, PyAny>>,
        partial: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let g = gl(py)?;
        let Some(plan) = engine::entry_plan(py, g, schema, engine::EntryPoint::LoadOrValidate)?
        else {
            return Ok(g.fallback.bind(py).clone());
        };
        let pl = &plan.get().plan;
        if !pl.validate_ok {
            stats::inc(&stats::PY_FALLBACK);
            return Ok(g.fallback.bind(py).clone());
        }
        stats::inc(&stats::NATIVE_VALIDATES);
        let none = py.None().into_bound(py);
        de::validate_impl(
            py,
            g,
            schema,
            pl,
            data,
            many.unwrap_or(&none),
            partial.unwrap_or(&none),
        )
    }

    /// Counters proving which path executed.
    #[pyfunction(name = "stats")]
    fn py_stats(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
        let d = PyDict::new(py);
        for (k, v) in stats::all() {
            d.set_item(k, v)?;
        }
        d.set_item("watched_dicts", watch::registry_size())?;
        d.set_item("cached_plans", engine::cached_plans(py))?;
        Ok(d)
    }

    #[pyfunction]
    fn reset_stats() {
        stats::reset();
    }

    /// Compile plans on the first call of a schema class instead of running that call on the
    /// Python path (see "first-use tiering" in engine.rs). Returns the previous setting.
    /// Test/benchmark helper; also enabled by `MARSHMALLOW_NATIVE_EAGER=1`.
    #[pyfunction]
    fn set_eager(eager: bool) -> bool {
        engine::EAGER.swap(eager, std::sync::atomic::Ordering::Relaxed)
    }

    /// Drop every cached plan (debug/test helper; plans are recompiled on next use).
    #[pyfunction]
    fn flush_plans(py: Python<'_>) {
        engine::flush_plans(py);
    }

    /// Debug helper: how the schema compiled (which parts run natively).
    #[pyfunction]
    fn plan_info<'py>(py: Python<'py>, schema: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
        let g = gl(py)?;
        let plan = engine::get_plan(py, g, schema)?;
        plan::describe(py, &plan.get().plan)
    }

    pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("AVAILABLE", true)?;
        m.add("UNAVAILABLE_REASON", m.py().None())?;
        m.add_function(wrap_pyfunction!(_init, m)?)?;
        m.add_function(wrap_pyfunction!(dump, m)?)?;
        m.add_function(wrap_pyfunction!(load, m)?)?;
        m.add_function(wrap_pyfunction!(do_load, m)?)?;
        m.add_function(wrap_pyfunction!(validate, m)?)?;
        m.add_function(wrap_pyfunction!(py_stats, m)?)?;
        m.add_function(wrap_pyfunction!(reset_stats, m)?)?;
        m.add_function(wrap_pyfunction!(plan_info, m)?)?;
        m.add_function(wrap_pyfunction!(flush_plans, m)?)?;
        m.add_function(wrap_pyfunction!(set_eager, m)?)?;
        m.add_class::<plan::PlanObj>()?;
        Ok(())
    }
}

/// Stub API on interpreters where the engine is not compiled (see `build.rs`).
#[cfg(not(ma_native))]
mod api {
    use pyo3::prelude::*;

    const REASON: &str = if cfg!(PyPy) {
        "PyPy: the native engine depends on CPython internals (dict watchers, object layout)"
    } else if cfg!(GraalPy) || cfg!(RustPython) {
        "non-CPython interpreter: the native engine depends on CPython internals"
    } else if cfg!(Py_GIL_DISABLED) {
        "free-threaded CPython build: the native engine's plan caches and borrowed-reference \
         fast paths rely on the GIL"
    } else if cfg!(Py_LIMITED_API) {
        "stable-ABI (abi3) build: the native engine needs the version-specific CPython API"
    } else {
        "CPython < 3.12: dict watchers (PyDict_AddWatcher), required for plan invalidation, \
         do not exist"
    };

    pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("AVAILABLE", false)?;
        m.add("UNAVAILABLE_REASON", REASON)?;
        Ok(())
    }
}

// With the engine compiled the interpreter always has a GIL (`ma_native` excludes free-threaded
// builds), so `gil_used = true` only documents the requirement; the stub keeps no state and is
// safe to use without the GIL, so it does not force a free-threaded interpreter to re-enable it.
#[cfg_attr(ma_native, pymodule(gil_used = true))]
#[cfg_attr(not(ma_native), pymodule(gil_used = false))]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    api::register(m)
}
