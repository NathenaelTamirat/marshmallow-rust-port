//! Plan invalidation through CPython (>= 3.12) dict watchers (C API `PyDict_AddWatcher`).
//!
//! Every dict whose content a compiled plan depends on is watched:
//! * per-instance dicts (schema `__dict__`, `fields`/`load_fields`/`dump_fields`/
//!   `declared_fields`, field instance `__dict__`) are registered with the flags of the plans
//!   that read them; a mutation invalidates exactly those plans;
//! * every other watched dict (class `__dict__`s along the MRO, `SchemaOpts.__dict__`,
//!   validator `__dict__`s, `SERIALIZATION_FUNCS`, module dicts, `_hooks`) is "shared": a
//!   mutation bumps the global `SHARED_GEN`, invalidating all plans and class caches.
//!
//! This is a strict refinement of the "global generation counter bumped by `__setattr__`"
//! design: it also catches in-place dict mutation and costs nothing at construction time.

use crate::pyutil::AddrMap;
use pyo3::ffi;
use pyo3::prelude::*;
use std::os::raw::c_int;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

type WatchCallback =
    extern "C" fn(c_int, *mut ffi::PyObject, *mut ffi::PyObject, *mut ffi::PyObject) -> c_int;

extern "C" {
    fn PyDict_AddWatcher(callback: WatchCallback) -> c_int;
}

// `PyDict_WatchEvent` values (identical in the 3.12 – 3.15 headers).
const EV_ADDED: c_int = 0;
const EV_DEALLOCATED: c_int = 5;

pub static SHARED_GEN: AtomicU64 = AtomicU64::new(1);
pub static INVALIDATIONS: AtomicU64 = AtomicU64::new(0);
/// Bumped by every invalidating event (never reset, unlike the `INVALIDATIONS` statistic).
static MUTATION_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Changes whenever a dict that some plan depends on was mutated (or shared state changed).
/// Container fields compare it between items: when it moved, user code run by an item may have
/// replaced `inner` / `key_field` / `value_field`, so the remaining items read them live, as
/// the reference re-evaluates `self.inner` etc. for every item.
#[inline]
pub fn mutation_mark() -> u64 {
    MUTATION_EPOCH.load(Ordering::Relaxed)
}
static WATCHER_ID: AtomicI32 = AtomicI32::new(-1);

pub struct PlanFlag {
    pub valid: AtomicBool,
}

impl PlanFlag {
    pub fn new() -> Arc<PlanFlag> {
        Arc::new(PlanFlag {
            valid: AtomicBool::new(true),
        })
    }
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.valid.load(Ordering::Relaxed)
    }
}

struct Entry {
    flags: Vec<Weak<PlanFlag>>,
    /// Which key mutations invalidate (see `Filter`).
    key_filter: Filter,
    prune_at: usize,
}

/// Key filter of a per-instance dict.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    /// every mutation invalidates
    All,
    /// schema `__dict__`: only `RELEVANT_SCHEMA_KEYS`
    Schema,
    /// field `__dict__`: everything except `_schema` (Nested's lazily cached schema, which
    /// plans never read: `Nested.schema` is evaluated on every use)
    Field,
    /// `Schema._hooks` (a `defaultdict(list)`): every event except the insertion of a new key.
    /// A plan stores the lists of the tags present at compile time and reads absent tags live
    /// at run time (`SchemaPlan::hook`), so adding a key — which the reference itself does
    /// lazily on the first `self._hooks[tag]` of every dump/load — cannot change what the plan
    /// computes. Replacing/deleting a present key, `clear()` and clone-updates still invalidate.
    Hooks,
}

static REGISTRY: Mutex<Option<AddrMap<Entry>>> = Mutex::new(None);

/// Keys of a schema instance `__dict__` whose (re)assignment changes what a plan computed.
const RELEVANT_SCHEMA_KEYS: &[&std::ffi::CStr] = &[
    c"fields",
    c"load_fields",
    c"dump_fields",
    c"declared_fields",
    c"error_messages",
    c"dict_class",
    c"opts",
    c"_hooks",
    c"get_attribute",
    c"handle_error",
    c"dump",
    c"load",
    c"validate",
    c"_do_load",
    c"_serialize",
    c"_deserialize",
    c"_invoke_dump_processors",
    c"_invoke_load_processors",
    c"_invoke_field_validators",
    c"_invoke_schema_validators",
    c"_invoke_processors",
    c"_run_validator",
    c"_call_and_store",
];

fn key_is_relevant(filter: Filter, event: c_int, key: *mut ffi::PyObject) -> bool {
    match filter {
        Filter::All => return true,
        Filter::Hooks => return event != EV_ADDED,
        Filter::Schema | Filter::Field => {}
    }
    if key.is_null() {
        return true;
    }
    // SAFETY: called from the dict-watcher callback with the GIL held; `key` is a live object
    // owned by the dict operation in progress. `PyUnicode_CompareWithASCIIString` never raises
    // (so no error indicator is touched inside the callback).
    unsafe {
        if ffi::PyUnicode_Check(key) == 0 {
            return true;
        }
        let eq = |k: &std::ffi::CStr| ffi::PyUnicode_CompareWithASCIIString(key, k.as_ptr()) == 0;
        match filter {
            Filter::Schema => RELEVANT_SCHEMA_KEYS.iter().any(|k| eq(k)),
            _ => !eq(c"_schema"),
        }
    }
}

extern "C" fn on_dict_event(
    event: c_int,
    dict: *mut ffi::PyObject,
    key: *mut ffi::PyObject,
    _new: *mut ffi::PyObject,
) -> c_int {
    // Never raises. Apart from reading `key`, the only Python work is `loops::before_mutation`
    // (read-only iteration of the still-unmodified dict, only while a native field loop runs
    // over it).
    if event != EV_DEALLOCATED {
        crate::loops::before_mutation(dict);
    }
    let addr = dict as usize;
    let mut guard = match REGISTRY.try_lock() {
        Ok(g) => g,
        Err(_) => {
            // Re-entrant notification while the registry is locked: be conservative.
            if event != EV_DEALLOCATED {
                SHARED_GEN.fetch_add(1, Ordering::Relaxed);
                MUTATION_EPOCH.fetch_add(1, Ordering::Relaxed);
            }
            return 0;
        }
    };
    let map = guard.get_or_insert_with(AddrMap::default);
    if event == EV_DEALLOCATED {
        map.remove(&addr);
        return 0;
    }
    match map.get_mut(&addr) {
        Some(entry) => {
            // Per-instance dict: the entry stays (so later mutations are never mistaken for
            // shared-state mutations); only the attached flags are consumed.
            if !key_is_relevant(entry.key_filter, event, key) {
                return 0;
            }
            if entry.flags.is_empty() {
                return 0;
            }
            for f in entry.flags.drain(..) {
                if let Some(f) = f.upgrade() {
                    f.valid.store(false, Ordering::Relaxed);
                }
            }
            entry.prune_at = 8;
            INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
            MUTATION_EPOCH.fetch_add(1, Ordering::Relaxed);
        }
        None => {
            SHARED_GEN.fetch_add(1, Ordering::Relaxed);
            INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
            MUTATION_EPOCH.fetch_add(1, Ordering::Relaxed);
        }
    }
    0
}

pub fn init_watcher(py: Python<'_>) -> PyResult<()> {
    if WATCHER_ID.load(Ordering::Relaxed) >= 0 {
        return Ok(());
    }
    // SAFETY: GIL held (Python token); `on_dict_event` is an `extern "C"` function with the
    // `PyDict_WatchCallback` signature that never unwinds and never raises.
    let id = unsafe { PyDict_AddWatcher(on_dict_event) };
    if id < 0 {
        return Err(PyErr::fetch(py));
    }
    WATCHER_ID.store(id, Ordering::Relaxed);
    Ok(())
}

#[inline]
fn watch_raw(dict: *mut ffi::PyObject) {
    let id = WATCHER_ID.load(Ordering::Relaxed);
    if id >= 0 {
        // SAFETY: GIL held (callers hold a `Bound`), `dict` is a live object pointer; a failure
        // (non-dict / bad id) only sets an error that is cleared immediately.
        unsafe {
            if ffi::PyDict_Check(dict) != 0 && ffi::PyDict_Watch(id, dict) < 0 {
                ffi::PyErr_Clear();
            }
        }
    }
}

/// Watch a dict whose mutation must invalidate every plan (shared state).
#[inline]
pub fn watch_shared(d: &Bound<'_, PyAny>) {
    watch_raw(d.as_ptr());
}

/// Watch a per-instance dict and attach a plan's flag to it.
pub fn watch_instance(d: &Bound<'_, PyAny>, flag: &Arc<PlanFlag>, key_filter: Filter) {
    let addr = d.as_ptr() as usize;
    {
        let mut guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(AddrMap::default);
        let e = map.entry(addr).or_insert_with(|| Entry {
            flags: Vec::new(),
            key_filter,
            prune_at: 8,
        });
        if e.key_filter != key_filter {
            e.key_filter = Filter::All;
        }
        e.flags.push(Arc::downgrade(flag));
        if e.flags.len() >= e.prune_at {
            e.flags.retain(|w| w.strong_count() > 0);
            e.prune_at = (e.flags.len() * 2).max(8);
        }
    }
    watch_raw(d.as_ptr());
}

/// `__dict__` of a heap type (watched for monkeypatching of class attributes).
pub fn type_dict<'py>(t: &Bound<'py, PyAny>) -> Option<Bound<'py, PyAny>> {
    // SAFETY: GIL held; `PyType_GetDict` (3.12) returns a new reference to `tp_dict` for a
    // type object (checked first), owned exactly once by the returned `Bound`.
    unsafe {
        if ffi::PyType_Check(t.as_ptr()) == 0 {
            return None;
        }
        let d = ffi::PyType_GetDict(t.as_ptr() as *mut ffi::PyTypeObject);
        Bound::from_owned_ptr_or_opt(t.py(), d)
    }
}

pub fn registry_size() -> usize {
    let guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|m| m.len()).unwrap_or(0)
}
