//! Exact `for name, field in self.dump_fields.items():` iteration state for the native field
//! loops of `Schema._serialize` / `Schema._deserialize`.
//!
//! The native loops walk the plan's snapshot of the fields mapping. When user code run by a
//! field mutates the mapping, the plan goes stale and the rest of the loop continues on the
//! Python objects ("resume"). The reference continues with *its* dict iterator, whose behaviour
//! after a mutation depends on CPython's entry layout (position, remaining length, dummies,
//! resizes): a same-size key swap can raise `RuntimeError("dictionary keys changed during
//! iteration")`, skip or revisit entries. Re-creating an iterator and skipping n entries cannot
//! reproduce that, so the resume needs an iterator in the reference's exact state:
//!
//! * exact dicts (the normal case) are watched by `watch.rs`; the dict watcher calls
//!   [`before_mutation`] *before* the dict is modified, and at that moment an iterator created
//!   on the still-unmodified dict and advanced past the entries the loop has consumed is in
//!   exactly the reference iterator's state. The mutation then applies to both alike. The
//!   loops only record their position (no Python objects, no per-field cost beyond a store);
//! * dict subclasses (whose `items()` may be user code, which must not run inside a watcher)
//!   get a real `iter(mapping.items())` advanced in lockstep with the loop.
//!
//! If the mapping was not mutated, the resume's re-created iterator is exact as well
//! (`ser::resume_items`).

use crate::pyutil::{is_exact_dict, GilCell};
use pyo3::ffi;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::PyIterator;

struct Active {
    dict: usize,
    /// Entries the reference iterator has yielded so far.
    consumed: usize,
    /// Materialized by `before_mutation`.
    iter: Option<Py<PyIterator>>,
}

/// Stack of running native field loops (nested for reentrant dumps/loads; a loop's entry is
/// identified by its index, which is stable because loops end in LIFO order). GIL-protected
/// (see `GilCell`): no Python code runs and no Python object is dropped inside `with`.
static ACTIVE: GilCell<Vec<Active>> = GilCell::new(Vec::new());

/// Position tracker of one native field loop over `mapping.items()`.
pub struct FieldLoop<'py> {
    py: Python<'py>,
    /// Index of the entry in `ACTIVE` (exact dicts).
    slot: Option<usize>,
    /// Real iterator advanced in lockstep (dict subclasses).
    lockstep: Option<Bound<'py, PyIterator>>,
}

impl<'py> FieldLoop<'py> {
    /// Called where the reference evaluates `iter(mapping.items())`.
    pub fn start(py: Python<'py>, mapping: &Bound<'py, PyAny>) -> PyResult<Self> {
        if is_exact_dict(mapping) {
            let dict = mapping.as_ptr() as usize;
            let slot = ACTIVE.with(py, |v| {
                v.push(Active {
                    dict,
                    consumed: 0,
                    iter: None,
                });
                v.len() - 1
            });
            Ok(FieldLoop {
                py,
                slot: Some(slot),
                lockstep: None,
            })
        } else {
            Ok(FieldLoop {
                py,
                slot: None,
                lockstep: Some(mapping.call_method0(intern!(py, "items"))?.try_iter()?),
            })
        }
    }

    /// The reference's `next()` for entry `i` (0-based), before the loop body runs.
    #[inline]
    pub fn step(&mut self, i: usize) -> PyResult<()> {
        if let Some(slot) = self.slot {
            ACTIVE.with(self.py, |v| {
                if let Some(a) = v.get_mut(slot) {
                    a.consumed = i + 1;
                }
            });
        } else if let Some(it) = self.lockstep.as_mut() {
            if let Some(r) = it.next() {
                r?;
            }
        }
        Ok(())
    }

    /// The iterator to continue with after the plan went stale: the reference's exact
    /// iterator if the mapping was mutated during the loop (or the lockstep one), otherwise
    /// None (the mapping is unchanged, so re-creating it and skipping is exact).
    pub fn resume_iter(&mut self) -> Option<Bound<'py, PyIterator>> {
        if let Some(it) = self.lockstep.take() {
            return Some(it);
        }
        let slot = self.slot?;
        let it = ACTIVE.with(self.py, |v| v.get_mut(slot).and_then(|a| a.iter.take()));
        it.map(|i| i.into_bound(self.py))
    }
}

impl Drop for FieldLoop<'_> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            // Normally the top entry (LIFO); `split_off` only if inner entries were left over.
            let (top, rest) = ACTIVE.with(self.py, |v| {
                if slot + 1 == v.len() {
                    (v.pop(), Vec::new())
                } else if slot < v.len() {
                    (None, v.split_off(slot))
                } else {
                    (None, Vec::new())
                }
            });
            drop(top);
            drop(rest);
        }
    }
}

/// Called by the dict watcher before the watched `dict` is modified (never for deallocation).
/// Materializes the reference iterator of every running loop over `dict` that has none yet.
pub fn before_mutation(dict: *mut ffi::PyObject) {
    // SAFETY: CPython calls dict watchers on the thread that mutates the dict, which is attached
    // (it holds the GIL: the engine is only built for GIL-enabled CPython, see build.rs).
    let py = unsafe { Python::assume_attached() };
    let addr = dict as usize;
    let pending: Vec<(usize, usize)> = ACTIVE.with(py, |v| {
        v.iter()
            .enumerate()
            .filter(|(_, a)| a.dict == addr && a.iter.is_none())
            .map(|(slot, a)| (slot, a.consumed))
            .collect()
    });
    if pending.is_empty() {
        return;
    }
    // Keep any exception that is already set (the mutation may happen during error handling).
    let saved = PyErr::take(py);
    // SAFETY: the watcher receives a borrowed reference to the live dict being modified.
    let d = unsafe { Bound::from_borrowed_ptr(py, dict) };
    for (slot, n) in pending {
        // Exact dict (see `FieldLoop::start`): `items()` and iteration run no Python code and
        // only read the dict, which is still unmodified here.
        let made = (|| -> PyResult<Py<PyIterator>> {
            let mut it = d.call_method0(intern!(py, "items"))?.try_iter()?;
            for _ in 0..n {
                if it.next().transpose()?.is_none() {
                    break;
                }
            }
            Ok(it.unbind())
        })();
        if let Ok(it) = made {
            let displaced = ACTIVE.with(py, |v| match v.get_mut(slot) {
                Some(a) if a.dict == addr && a.iter.is_none() => a.iter.replace(it),
                _ => Some(it),
            });
            drop(displaced);
        }
        // On error (not expected) the loop keeps no iterator and resumes by re-iteration.
    }
    if let Some(e) = saved {
        e.restore(py);
    }
}
