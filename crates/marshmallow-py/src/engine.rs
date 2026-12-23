//! Shared engine pieces: plan lookup/caching, hook (processor) invocation, Nested resolution.

use crate::globals::G;
use crate::plan::{compile_schema, NestedP, PlanObj};
use crate::pyutil::*;
use crate::stats;
use crate::watch;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyList, PyTuple, PyType, PyWeakrefReference};
use std::sync::atomic::{AtomicBool, Ordering};

// ------------------------------------------------------------------ plan side table
//
// Compiled plans live in a native side table keyed by the schema's address, NOT on the schema
// object: the original `Schema` has neither `__slots__` nor a hidden `__dict__` key, and both
// are observable (slot layout conflicts with slotted mixins, `__getstate__` shape, `vars()`).
//
// A plan holds strong references into the schema's object graph (the owner, its bound
// methods, its fields — whose `parent` points back at the schema), so a table entry keeps its
// schema alive and the address key can never be reused by another object while the entry
// exists (copies/unpickled schemas always get their own plan). The garbage collector cannot
// see the table's edges, so entries are released by the table itself, through a `gc.callbacks`
// hook that runs before every collection:
//   * young/middle collections (generation 0/1) drop the entries that were not used since the
//     previous collection, so schemas that became garbage are collected about as soon as in the
//     pure-Python implementation, while plans of schemas in active use survive;
//   * full collections (generation 2, including every explicit `gc.collect()`) drop all entries;
//   * the table never exceeds `PLAN_TABLE_CAP` entries (flushed when full).
// Dropped plans of live schemas are simply recompiled on their next use.

/// Upper bound of cached plans (bounds the memory retained between collections).
const PLAN_TABLE_CAP: usize = 512;

struct Entry {
    plan: Py<PlanObj>,
    /// `EPOCH` of the last use
    epoch: u64,
}

type PlanMap = AddrMap<Entry>;

/// GIL-protected (see `GilCell`): no Python object is dropped (decref'd) and no Python API that
/// can run arbitrary code is called inside `with`; displaced entries are dropped afterwards.
struct Table {
    map: PlanMap,
    /// Incremented by every garbage collection (see `gc_start`).
    epoch: u64,
}

static PLANS: GilCell<Option<Table>> = GilCell::new(None);

#[inline]
fn table_get(py: Python<'_>, key: usize) -> Option<Py<PlanObj>> {
    PLANS.with(py, |t| {
        let t = t.as_mut()?;
        let epoch = t.epoch;
        let e = t.map.get_mut(&key)?;
        e.epoch = epoch;
        Some(e.plan.clone_ref(py))
    })
}

fn table_put(py: Python<'_>, key: usize, plan: Py<PlanObj>) {
    let (old, flushed) = PLANS.with(py, |t| {
        let t = t.get_or_insert_with(|| Table {
            map: PlanMap::default(),
            epoch: 0,
        });
        let flushed = if t.map.len() >= PLAN_TABLE_CAP && !t.map.contains_key(&key) {
            Some(std::mem::take(&mut t.map))
        } else {
            None
        };
        let epoch = t.epoch;
        (t.map.insert(key, Entry { plan, epoch }), flushed)
    });
    drop(old);
    drop(flushed);
}

/// Drop every cached plan (they are recompiled on next use).
pub fn flush_plans(py: Python<'_>) {
    let taken = PLANS.with(py, |t| t.as_mut().map(|t| std::mem::take(&mut t.map)));
    drop(taken);
}

/// Called at the start of every garbage collection (see the table comment above).
pub fn gc_start(py: Python<'_>, generation: i64) {
    prune_seen_classes(py);
    if generation >= 2 {
        flush_plans(py);
        return;
    }
    let idle: Vec<Entry> = PLANS.with(py, |t| {
        let Some(t) = t.as_mut() else {
            return Vec::new();
        };
        let cur = t.epoch;
        t.epoch += 1;
        if t.map.values().all(|e| e.epoch == cur) {
            return Vec::new();
        }
        let keys: Vec<usize> = t
            .map
            .iter()
            .filter(|(_, e)| e.epoch != cur)
            .map(|(k, _)| *k)
            .collect();
        keys.iter().filter_map(|k| t.map.remove(k)).collect()
    });
    drop(idle);
}

pub fn cached_plans(py: Python<'_>) -> usize {
    PLANS.with(py, |t| t.as_ref().map(|t| t.map.len()).unwrap_or(0))
}

/// The cached plan of `schema`, if it is still valid.
#[inline]
fn cached_plan<'py>(py: Python<'py>, schema: &Bound<'py, PyAny>) -> Option<Bound<'py, PlanObj>> {
    let p = table_get(py, schema.as_ptr() as usize)?.into_bound(py);
    let pl = &p.get().plan;
    // The entry keeps its owner alive, so an address match is an identity match.
    if pl.owner.as_ptr() == schema.as_ptr()
        && pl.flag.is_valid()
        && pl.shared_gen == watch::SHARED_GEN.load(Ordering::Relaxed)
    {
        Some(p)
    } else {
        None
    }
}

fn compile_and_cache<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PlanObj>> {
    stats::inc(&stats::PLAN_COMPILES);
    let plan = compile_schema(py, g, schema)?;
    let obj = Bound::new(py, PlanObj { plan })?;
    table_put(py, schema.as_ptr() as usize, obj.clone().unbind());
    Ok(obj)
}

/// Fetch the cached plan of `schema` or compile (and cache) a new one. Used where a plan is
/// required (nested schemas of a running plan, `plan_info`); entry points use `entry_plan`.
pub fn get_plan<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PlanObj>> {
    match cached_plan(py, schema) {
        Some(p) => Ok(p),
        None => compile_and_cache(py, g, schema),
    }
}

// ------------------------------------------------------------------ first-use tiering
//
// Compiling a plan (plus the per-class analysis of a class seen for the first time) costs about
// as much as running the call once on the Python path, so it only pays off for schemas that are
// used more than once. The first top-level dump/load/validate of a schema *class* therefore runs
// on the Python path (i.e. exactly the original implementation) and only records the class;
// every later call, on any instance of that class, compiles and uses a plan as before. This
// keeps "define a schema class, dump once" (cold start) at pure-Python cost while warm paths are
// unchanged after the first call.
//
// Classes are remembered through weak references (keyed by address, checked for identity), so
// nothing is kept alive and a new class that reuses a dead class's address is still new. Dead
// entries are pruned at every garbage collection; when the table is full of live classes, new
// classes are compiled immediately (no tiering) rather than evicting anything. Tiering is a
// pure performance choice: both paths produce the same results.

/// Bound on remembered (live) classes; beyond it, first calls compile directly.
const SEEN_CAP: usize = 4096;

/// GIL-protected (see `GilCell`); displaced weakrefs are dropped outside `with`.
static SEEN_CLASSES: GilCell<Option<AddrMap<Py<PyWeakrefReference>>>> = GilCell::new(None);

/// Disables tiering (compile on the first call); `set_eager()` / `MARSHMALLOW_NATIVE_EAGER=1`.
pub static EAGER: AtomicBool = AtomicBool::new(false);

/// True the first time the class `ty` is seen (and remembers it).
fn first_use(py: Python<'_>, ty: &Bound<'_, PyType>) -> bool {
    let key = ty.as_ptr() as usize;
    let known = SEEN_CLASSES.with(py, |s| {
        s.as_ref()
            .and_then(|m| m.get(&key))
            .map(|w| w.clone_ref(py))
    });
    if let Some(w) = known {
        if matches!(w.bind(py).upgrade(), Some(t) if t.as_ptr() == ty.as_ptr()) {
            return false;
        }
    }
    if SEEN_CLASSES.with(py, |s| s.as_ref().is_some_and(|m| m.len() >= SEEN_CAP)) {
        // Table full (only live classes remain after pruning): compile instead of deferring,
        // so no class is ever kept on the Python path by eviction.
        return false;
    }
    let Ok(w) = PyWeakrefReference::new(ty) else {
        // Not weak-referenceable: never defer (compiling is always correct).
        return false;
    };
    let w = w.unbind();
    let old = SEEN_CLASSES.with(py, |s| {
        s.get_or_insert_with(AddrMap::default).insert(key, w)
    });
    drop(old);
    true
}

/// Forget classes that died (their weakrefs are dead), so the table does not retain one dead
/// weakref per short-lived class until it is full. Called at the start of every collection.
fn prune_seen_classes(py: Python<'_>) {
    let Some(mut map) = SEEN_CLASSES.with(py, |s| s.take()) else {
        return;
    };
    // Outside `with`: `upgrade` creates (and drops) a temporary strong reference.
    map.retain(|_, w| w.bind(py).upgrade().is_some());
    let displaced = SEEN_CLASSES.with(py, |s| s.replace(map));
    drop(displaced);
}

/// Which `marshmallow._native` entry point asks for a plan (see `entry_plan`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    Dump,
    /// `Schema.load` / `Schema.validate`: their Python bodies call `self._do_load(...)`.
    LoadOrValidate,
    DoLoad,
}

/// Schema (address) whose `load`/`validate` was just deferred to the Python path: the
/// `_do_load` call that the Python body makes next is deferred as well, so the whole first call
/// runs on the Python path. A stale value can only cause one extra Python-path call.
static PENDING_DO_LOAD: GilCell<usize> = GilCell::new(0);

/// Plan for a top-level entry point; `None` means "run this call on the Python path" (first
/// use of the schema's class, see above).
#[inline]
pub fn entry_plan<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    entry: EntryPoint,
) -> PyResult<Option<Bound<'py, PlanObj>>> {
    if let Some(p) = cached_plan(py, schema) {
        return Ok(Some(p));
    }
    let key = schema.as_ptr() as usize;
    if entry == EntryPoint::DoLoad && PENDING_DO_LOAD.with(py, |p| std::mem::replace(p, 0)) == key {
        return Ok(None);
    }
    if !EAGER.load(Ordering::Relaxed) && first_use(py, &schema.get_type()) {
        stats::inc(&stats::FIRST_USE_PYTHON);
        if entry == EntryPoint::LoadOrValidate {
            PENDING_DO_LOAD.with(py, |p| *p = key);
        }
        return Ok(None);
    }
    compile_and_cache(py, g, schema).map(Some)
}

/// `Nested.schema` (cached `_schema` when it was set at compile time).
pub fn resolve_nested<'py>(py: Python<'py>, n: &NestedP) -> PyResult<Bound<'py, PyAny>> {
    match &n.resolved {
        Some(s) => Ok(s.bind(py).clone()),
        None => n.field.bind(py).getattr(intern!(py, "schema")),
    }
}

fn unpack3<'py>(
    entry: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    if is_exact_tuple(entry) {
        let t = entry.cast::<PyTuple>().map_err(PyErr::from)?;
        if t.len() == 3 {
            return Ok((t.get_item(0)?, t.get_item(1)?, t.get_item(2)?));
        }
    }
    let items: Vec<Bound<'py, PyAny>> = entry.try_iter()?.collect::<PyResult<_>>()?;
    if items.len() != 3 {
        return Err(pyo3::exceptions::PyValueError::new_err(
            if items.len() > 3 {
                "too many values to unpack (expected 3)".to_string()
            } else {
                format!(
                    "not enough values to unpack (expected 3, got {})",
                    items.len()
                )
            },
        ));
    }
    match <[Bound<'py, PyAny>; 3]>::try_from(items) {
        Ok([a, b, c]) => Ok((a, b, c)),
        Err(_) => Err(pyo3::exceptions::PyValueError::new_err("expected 3 values")),
    }
}

/// `Schema._invoke_processors(tag, pass_collection=..., data=..., many=..., original_data=..., **kwargs)`.
/// `load_kw` = Some((partial, unknown)) for load processors.
#[allow(clippy::too_many_arguments)]
pub fn invoke_processors<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    hooks: &Bound<'py, PyAny>,
    pass_collection: bool,
    mut data: Bound<'py, PyAny>,
    many: &Bound<'py, PyAny>,
    original: &Bound<'py, PyAny>,
    load_kw: Option<(&Bound<'py, PyAny>, &Bound<'py, PyAny>)>,
) -> PyResult<Bound<'py, PyAny>> {
    let many_t = many.is_truthy()?;
    let kwnames = if load_kw.is_some() {
        g.kw_many_partial_unknown.bind(py)
    } else {
        g.kw_many.bind(py)
    };
    // `for attr_name, hook_many, processor_kwargs in self._hooks[tag]:` over the live list
    // (index iteration re-reads the length each step, exactly like a list iterator).
    let list = if is_exact_list(hooks) {
        Some(hooks.cast::<PyList>().map_err(PyErr::from)?)
    } else {
        None
    };
    let generic: Vec<Bound<'py, PyAny>> = match list {
        Some(_) => Vec::new(),
        None => hooks.try_iter()?.collect::<PyResult<_>>()?,
    };
    let mut i = 0usize;
    loop {
        let entry = match list {
            Some(l) => {
                if i >= l.len() {
                    break;
                }
                l.get_item(i)?
            }
            None => match generic.get(i) {
                Some(e) => e.clone(),
                None => break,
            },
        };
        i += 1;
        let (attr_name, hook_many, processor_kwargs) = unpack3(&entry)?;
        // `if hook_many != pass_collection: continue`
        let same = if is_true_or_false(&hook_many) {
            hook_many.is(PyBool::new(py, true).as_any()) == pass_collection
        } else {
            !py_ne(&hook_many, PyBool::new(py, pass_collection).as_any())?
        };
        if !same {
            continue;
        }
        let processor = schema.getattr(
            attr_name
                .cast::<pyo3::types::PyString>()
                .map_err(PyErr::from)?,
        )?;
        let po = if is_exact_dict(&processor_kwargs) {
            processor_kwargs
                .cast::<PyDict>()
                .map_err(PyErr::from)?
                .get_item(intern!(py, "pass_original"))?
        } else {
            Some(
                processor_kwargs
                    .call_method1(intern!(py, "get"), (intern!(py, "pass_original"), false))?,
            )
        };
        let pass_original = match po {
            Some(v) => v.is_truthy()?,
            None => false,
        };
        let call = |a: &Bound<'py, PyAny>,
                    b: Option<&Bound<'py, PyAny>>|
         -> PyResult<Bound<'py, PyAny>> {
            match (b, load_kw) {
                (None, None) => vcall(&processor, &[a, many], Some(kwnames)),
                (Some(b), None) => vcall(&processor, &[a, b, many], Some(kwnames)),
                (None, Some((p, u))) => vcall(&processor, &[a, many, p, u], Some(kwnames)),
                (Some(b), Some((p, u))) => vcall(&processor, &[a, b, many, p, u], Some(kwnames)),
            }
        };
        if many_t && !pass_collection {
            let out = PyList::empty(py);
            if pass_original {
                let z = vcall(g.zip_longest.bind(py), &[&data, original], None)?;
                for pair in z.try_iter()? {
                    let pair = pair?;
                    let t = pair.cast::<PyTuple>().map_err(PyErr::from)?;
                    out.append(call(&t.get_item(0)?, Some(&t.get_item(1)?))?)?;
                }
            } else {
                for item in data.try_iter()? {
                    out.append(call(&item?, None)?)?;
                }
            }
            data = out.into_any();
        } else if pass_original {
            data = call(&data, Some(original))?;
        } else {
            data = call(&data, None)?;
        }
    }
    Ok(data)
}
