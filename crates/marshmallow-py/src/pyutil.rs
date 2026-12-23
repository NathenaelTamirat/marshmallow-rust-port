//! Thin, audited wrappers around CPython C-API calls that PyO3 does not expose (or exposes
//! with extra overhead).
//!
//! SAFETY (module-wide invariant): every function here requires the GIL (enforced by taking a
//! `Python<'py>` token or a `Bound<'py, _>`), passes only valid, live object pointers obtained from
//! `Bound` values that outlive the call, and converts every returned reference with the correct
//! ownership (`from_owned_ptr_*` for new references, `from_borrowed_ptr` for borrowed ones).
//! Type-check macros (`Py*_Check*`, `Py_TYPE`) only read the object header of such pointers.
//! Every `unsafe` block in this file relies on exactly this invariant; blocks with additional
//! requirements carry their own SAFETY note. The behaviour of each wrapper is exercised by the
//! original test-suite and `python_tests_native/` (which run every code path through them).

use pyo3::exceptions::{PyRecursionError, PyTypeError};
use pyo3::ffi;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString, PyTuple};
use std::cell::Cell;
use std::os::raw::c_int;

// `_PyObject_LookupAttr` is exported (PyAPI_FUNC in cpython/object.h) on 3.12; 3.13 made it
// public as `PyObject_GetOptionalAttr` and dropped the private name from the headers, so the
// public function is used there (the engine is only compiled for >= 3.12, see build.rs).
#[cfg(not(Py_3_13))]
extern "C" {
    fn _PyObject_LookupAttr(
        obj: *mut ffi::PyObject,
        name: *mut ffi::PyObject,
        res: *mut *mut ffi::PyObject,
    ) -> c_int;
}

/// `getattr(obj, name)` that reports a missing attribute as 0 without raising
/// (1 + new reference in `*res` when found, -1 + error set on any other failure).
///
/// # Safety
/// GIL held; `obj` and `name` are live object pointers; `res` is a valid out-pointer.
#[inline]
unsafe fn get_optional_attr(
    obj: *mut ffi::PyObject,
    name: *mut ffi::PyObject,
    res: *mut *mut ffi::PyObject,
) -> c_int {
    // SAFETY: forwarded caller contract; both functions have identical semantics.
    #[cfg(Py_3_13)]
    unsafe {
        ffi::PyObject_GetOptionalAttr(obj, name, res)
    }
    #[cfg(not(Py_3_13))]
    unsafe {
        _PyObject_LookupAttr(obj, name, res)
    }
}

pub type Obj = Py<PyAny>;

/// `getattr(obj, "<literal>")` with the attribute name interned once per call site.
#[macro_export]
macro_rules! gat {
    ($o:expr, $n:literal) => {{
        let o = $o;
        o.getattr(pyo3::intern!(o.py(), $n))
    }};
}

// ------------------------------------------------------------------ GIL-protected state

/// Global state whose every access happens with the GIL held, without a lock.
///
/// Sound because the engine is only compiled for GIL-enabled CPython (`cfg(ma_native)`, see
/// build.rs): holding a `Python<'_>` token excludes every other thread. Accessors take the
/// token and run a closure that must not call into Python (which could release the GIL or
/// re-enter the same cell); values that may run Python code when dropped are moved out of the
/// closure and dropped after it returns.
pub struct GilCell<T>(std::cell::UnsafeCell<T>);

// SAFETY: see the type documentation — all access is serialised by the GIL.
unsafe impl<T: Send> Sync for GilCell<T> {}

impl<T> GilCell<T> {
    pub const fn new(v: T) -> Self {
        GilCell(std::cell::UnsafeCell::new(v))
    }
    #[inline]
    pub fn with<R>(&self, _py: Python<'_>, f: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: the GIL token excludes other threads, and `f` (per the contract above) does
        // not re-enter this cell, so this is the only live reference.
        f(unsafe { &mut *self.0.get() })
    }
}

/// Hasher for maps keyed by object addresses (or other word-sized keys): a multiplicative
/// mix instead of SipHash (keys are not attacker-controlled hash-flooding inputs).
#[derive(Default)]
pub struct AddrHasher(u64);
impl std::hash::Hasher for AddrHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 << 8 | u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        // Object addresses are 16-byte aligned: drop the always-zero bits, then mix (combined
        // with the previous state for multi-word keys).
        self.0 = (self.0.rotate_left(17) ^ ((n as u64) >> 4)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}
/// `HashMap` keyed by an object address.
pub type AddrMap<V> =
    std::collections::HashMap<usize, V, std::hash::BuildHasherDefault<AddrHasher>>;

type StrCache = Option<
    std::collections::HashMap<
        (usize, usize),
        Py<PyString>,
        std::hash::BuildHasherDefault<AddrHasher>,
    >,
>;
static STR_CACHE: GilCell<StrCache> = GilCell::new(None);

/// Interned Python string for a `'static` Rust string, created once per process (the compiler
/// looks attribute names up by `&'static str`; creating and interning a new `str` per lookup
/// dominated plan-compilation time).
#[inline]
pub fn istr<'py>(py: Python<'py>, s: &'static str) -> Bound<'py, PyString> {
    let key = (s.as_ptr() as usize, s.len());
    if let Some(v) = STR_CACHE.with(py, |c| {
        c.as_ref()
            .and_then(|m| m.get(&key))
            .map(|v| v.clone_ref(py))
    }) {
        return v.into_bound(py);
    }
    let v = PyString::intern(py, s);
    let stored = v.clone().unbind();
    STR_CACHE.with(py, |c| {
        c.get_or_insert_with(Default::default).insert(key, stored)
    });
    v
}

/// `getattr(obj, name, <absent>)`: Ok(None) iff the lookup raised AttributeError.
#[inline]
pub fn lookup_attr<'py>(
    obj: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let py = obj.py();
    let mut res: *mut ffi::PyObject = std::ptr::null_mut();
    // SAFETY: see module invariant.
    let rc = unsafe { get_optional_attr(obj.as_ptr(), name.as_ptr(), &mut res) };
    if rc < 0 {
        return Err(PyErr::fetch(py));
    }
    if rc == 0 {
        return Ok(None);
    }
    // SAFETY: rc == 1 => `res` is a new reference.
    Ok(Some(unsafe { Bound::from_owned_ptr(py, res) }))
}

/// `object.__getattribute__(obj, name)` with absent -> None (bypasses custom `__getattr__`).
#[inline]
pub fn generic_getattr_opt<'py>(
    obj: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let py = obj.py();
    // SAFETY: see module invariant.
    let r = unsafe { ffi::PyObject_GenericGetAttr(obj.as_ptr(), name.as_ptr()) };
    if r.is_null() {
        let e = PyErr::fetch(py);
        if e.is_instance_of::<pyo3::exceptions::PyAttributeError>(py) {
            return Ok(None);
        }
        return Err(e);
    }
    Ok(Some(unsafe { Bound::from_owned_ptr(py, r) }))
}

/// `object.__setattr__(obj, name, value)`.
#[inline]
pub fn generic_setattr(
    obj: &Bound<'_, PyAny>,
    name: &Bound<'_, PyString>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    // SAFETY: see module invariant.
    let rc = unsafe { ffi::PyObject_GenericSetAttr(obj.as_ptr(), name.as_ptr(), value.as_ptr()) };
    if rc < 0 {
        return Err(PyErr::fetch(obj.py()));
    }
    Ok(())
}

/// Vectorcall `f(*args, **dict(zip(kwnames, kwvalues)))`; `args` holds positional args
/// followed by keyword values (as CPython's vectorcall protocol).
#[inline]
pub fn vcall<'py>(
    f: &Bound<'py, PyAny>,
    args: &[&Bound<'py, PyAny>],
    kwnames: Option<&Bound<'py, PyTuple>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = f.py();
    let nkw = kwnames.map(|k| k.len()).unwrap_or(0);
    debug_assert!(args.len() >= nkw);
    let nargs = args.len() - nkw;
    let mut small: [*mut ffi::PyObject; 8] = [std::ptr::null_mut(); 8];
    let mut big: Vec<*mut ffi::PyObject>;
    let ptrs: &[*mut ffi::PyObject] = if args.len() <= 8 {
        for (i, a) in args.iter().enumerate() {
            small[i] = a.as_ptr();
        }
        &small[..args.len()]
    } else {
        big = Vec::with_capacity(args.len());
        big.extend(args.iter().map(|a| a.as_ptr()));
        &big[..]
    };
    let kw = kwnames.map(|k| k.as_ptr()).unwrap_or(std::ptr::null_mut());
    // SAFETY: `ptrs` holds borrowed pointers kept alive by `args` for the duration of the call.
    let r =
        unsafe { ffi::PyObject_Vectorcall(f.as_ptr(), ptrs.as_ptr(), nargs as libc::size_t, kw) };
    unsafe { Bound::from_owned_ptr_or_err(py, r) }
}

#[inline]
pub fn call0<'py>(f: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    vcall(f, &[], None)
}
#[inline]
pub fn call1<'py>(f: &Bound<'py, PyAny>, a: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    vcall(f, &[a], None)
}

#[inline]
pub fn is_exact_dict(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyDict_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_dict(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyDict_Check(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_list(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyList_Check(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_exact_list(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyList_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_exact_tuple(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyTuple_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_str(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyUnicode_Check(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_exact_str(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyUnicode_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_bytes(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyBytes_Check(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_exact_int(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyLong_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_exact_float(o: &Bound<'_, PyAny>) -> bool {
    unsafe { ffi::PyFloat_CheckExact(o.as_ptr()) != 0 }
}
#[inline]
pub fn is_true_or_false(o: &Bound<'_, PyAny>) -> bool {
    let p = o.as_ptr();
    unsafe { p == ffi::Py_True() || p == ffi::Py_False() }
}
#[inline]
pub fn type_ptr(o: &Bound<'_, PyAny>) -> *mut ffi::PyTypeObject {
    unsafe { ffi::Py_TYPE(o.as_ptr()) }
}

/// `str(o)` (PyObject_Str).
#[inline]
pub fn py_str<'py>(o: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = o.py();
    unsafe { Bound::from_owned_ptr_or_err(py, ffi::PyObject_Str(o.as_ptr())) }
}
/// `int(o)` (PyNumber_Long — the exact semantics of the one-argument `int()` call).
#[inline]
pub fn py_int<'py>(o: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = o.py();
    unsafe { Bound::from_owned_ptr_or_err(py, ffi::PyNumber_Long(o.as_ptr())) }
}
/// `float(o)` (PyNumber_Float — the exact semantics of the one-argument `float()` call).
#[inline]
pub fn py_float<'py>(o: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = o.py();
    unsafe { Bound::from_owned_ptr_or_err(py, ffi::PyNumber_Float(o.as_ptr())) }
}

/// `obj[key]` with `KeyError` -> `Ok(None)`.
pub fn getitem_opt<'py>(
    obj: &Bound<'py, PyAny>,
    key: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if is_exact_dict(obj) {
        // SAFETY: exact dict.
        let d = unsafe { obj.cast_unchecked::<PyDict>() };
        return d.get_item(key);
    }
    match obj.get_item(key) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.is_instance_of::<pyo3::exceptions::PyKeyError>(obj.py()) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `obj[key] = value`.
#[inline]
pub fn setitem(
    obj: &Bound<'_, PyAny>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let rc = unsafe {
        if ffi::PyDict_CheckExact(obj.as_ptr()) != 0 {
            ffi::PyDict_SetItem(obj.as_ptr(), key.as_ptr(), value.as_ptr())
        } else {
            ffi::PyObject_SetItem(obj.as_ptr(), key.as_ptr(), value.as_ptr())
        }
    };
    if rc < 0 {
        return Err(PyErr::fetch(obj.py()));
    }
    Ok(())
}

/// Rich comparison `a == b` / `a != b` truthiness with a fast identity/str path.
pub fn py_eq(a: &Bound<'_, PyAny>, b: &Bound<'_, PyAny>) -> PyResult<bool> {
    if is_exact_str(a) && is_exact_str(b) {
        if a.is(b) {
            return Ok(true);
        }
        let r = unsafe { ffi::PyUnicode_Compare(a.as_ptr(), b.as_ptr()) };
        return Ok(r == 0);
    }
    a.eq(b)
}
pub fn py_ne(a: &Bound<'_, PyAny>, b: &Bound<'_, PyAny>) -> PyResult<bool> {
    if is_exact_str(a) && is_exact_str(b) {
        if a.is(b) {
            return Ok(false);
        }
        let r = unsafe { ffi::PyUnicode_Compare(a.as_ptr(), b.as_ptr()) };
        return Ok(r != 0);
    }
    a.ne(b)
}

/// Raise `exc` (an exception *instance*) the way a Python `raise exc` statement does,
/// i.e. with implicit `__context__` chaining to the exception currently being handled.
pub fn raise_instance(py: Python<'_>, exc: &Bound<'_, PyAny>) -> PyErr {
    // SAFETY: module invariant; `PyErr_SetObject` borrows both arguments (no reference is
    // stolen) and the error indicator it sets is taken immediately by `PyErr::fetch`.
    unsafe {
        let ty = ffi::Py_TYPE(exc.as_ptr()) as *mut ffi::PyObject;
        ffi::PyErr_SetObject(ty, exc.as_ptr());
    }
    PyErr::fetch(py)
}

/// `raise new from cause` (sets `__cause__`, `__context__`, `__suppress_context__`).
pub fn raise_from(py: Python<'_>, new: PyErr, cause: PyErr) -> PyErr {
    let newv = new.into_value(py);
    let causev = cause.into_value(py);
    // SAFETY: module invariant; `newv` is an exception instance (from a PyErr).
    unsafe {
        // PyException_SetCause steals a reference and sets __suppress_context__ = True.
        ffi::PyException_SetCause(newv.as_ptr(), causev.clone_ref(py).into_ptr());
        ffi::PyException_SetContext(newv.as_ptr(), causev.into_ptr());
    }
    PyErr::from_value(newv.into_bound(py).into_any())
}

/// Set `err.__context__ = handled` (implicit chaining for exceptions raised inside an
/// `except` block of the reference implementation), unless it is the same object.
pub fn chain_context(py: Python<'_>, err: PyErr, handled: &PyErr) -> PyErr {
    let v = err.into_value(py);
    let h = handled.value(py);
    if !v.bind(py).is(h) {
        // SAFETY: module invariant; `PyException_SetContext` steals the new reference we pass.
        unsafe {
            ffi::PyException_SetContext(v.as_ptr(), h.clone().into_any().unbind().into_ptr());
        }
    }
    PyErr::from_value(v.into_bound(py).into_any())
}

/// Implicit chaining of an exception that escaped from code the reference runs inside an
/// `except ... as handled:` block (e.g. `raise self.make_error(...) from error` where
/// `make_error` itself fails): the reference's innermost raised exception gets
/// `__context__ = handled` — i.e. the end of `err`'s existing `__context__` chain. Nothing is
/// changed if `handled` is already part of that chain.
pub fn chain_at_end(py: Python<'_>, err: PyErr, handled: &PyErr) -> PyErr {
    let v = err.into_value(py);
    let h = handled.value(py);
    // SAFETY: module invariant; `PyException_GetContext` returns a new reference (or NULL) for
    // an exception instance, which `from_owned_ptr_or_opt` owns; `PyException_SetContext`
    // steals the reference passed to it.
    unsafe {
        let mut cur = v.bind(py).clone().into_any();
        let mut depth = 0;
        loop {
            if cur.is(h) {
                return PyErr::from_value(v.into_bound(py).into_any());
            }
            match Bound::from_owned_ptr_or_opt(py, ffi::PyException_GetContext(cur.as_ptr())) {
                Some(next) if depth < 1000 => {
                    cur = next;
                    depth += 1;
                }
                Some(_) => return PyErr::from_value(v.into_bound(py).into_any()),
                None => break,
            }
        }
        ffi::PyException_SetContext(cur.as_ptr(), h.clone().into_any().unbind().into_ptr());
    }
    PyErr::from_value(v.into_bound(py).into_any())
}

/// Raise TypeError if `obj` is not an exception instance (what `raise obj` would do).
pub fn err_from_raised_object(py: Python<'_>, obj: Bound<'_, PyAny>) -> PyErr {
    if unsafe { ffi::PyExceptionInstance_Check(obj.as_ptr()) } != 0 {
        raise_instance(py, &obj)
    } else {
        PyTypeError::new_err("exceptions must derive from BaseException")
    }
}

// ------------------------------------------------------------------ recursion / stack guard

thread_local! {
    static STACK_LOW: Cell<usize> = const { Cell::new(0) };
}

fn stack_low_bound() -> usize {
    STACK_LOW.with(|c| {
        let v = c.get();
        if v != 0 {
            return v;
        }
        let low = compute_stack_low();
        c.set(low);
        low
    })
}

#[cfg(target_os = "macos")]
fn compute_stack_low() -> usize {
    // SAFETY: plain libc queries about the calling thread; no pointers are dereferenced.
    unsafe {
        let t = libc::pthread_self();
        let top = libc::pthread_get_stackaddr_np(t) as usize;
        let size = libc::pthread_get_stacksize_np(t);
        top.saturating_sub(size)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn compute_stack_low() -> usize {
    // SAFETY: `attr` is a zeroed, locally owned pthread_attr_t initialised by
    // pthread_getattr_np and destroyed before returning.
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return 1;
        }
        let mut addr: *mut libc::c_void = std::ptr::null_mut();
        let mut size: libc::size_t = 0;
        libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
        libc::pthread_attr_destroy(&mut attr);
        addr as usize
    }
}

#[cfg(not(unix))]
fn compute_stack_low() -> usize {
    1
}

/// Bytes of native stack that must remain free when entering another nested schema level
/// (leaves room for Python callbacks executed below this frame).
const STACK_RESERVE: usize = 256 * 1024;

/// RAII guard combining CPython's C recursion counter with a native stack-space check, so
/// unbounded nesting raises `RecursionError` (like the reference implementation) instead of
/// overflowing the thread's stack.
pub struct RecursionGuard {
    _priv: (),
}

impl RecursionGuard {
    #[inline]
    pub fn enter(_py: Python<'_>) -> PyResult<RecursionGuard> {
        let marker = 0u8;
        let sp = &marker as *const u8 as usize;
        let low = stack_low_bound();
        if low > 1 && sp < low + STACK_RESERVE {
            return Err(PyRecursionError::new_err(
                "maximum recursion depth exceeded while calling a Python object",
            ));
        }
        // SAFETY: GIL held; paired with Py_LeaveRecursiveCall in Drop.
        let rc =
            unsafe { ffi::Py_EnterRecursiveCall(c" while serializing a nested schema".as_ptr()) };
        if rc != 0 {
            return Err(PyErr::fetch(_py));
        }
        Ok(RecursionGuard { _priv: () })
    }
}

impl Drop for RecursionGuard {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: GIL is held for the whole lifetime of the guard (it never crosses a
        // `Python::detach`), matching the Py_EnterRecursiveCall above.
        unsafe { ffi::Py_LeaveRecursiveCall() };
    }
}

/// `getattr(obj, name)` for an arbitrary `name` object (TypeError for non-str, as builtin).
pub fn getattr_any<'py>(
    obj: &Bound<'py, PyAny>,
    name: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    unsafe {
        Bound::from_owned_ptr_or_err(obj.py(), ffi::PyObject_GetAttr(obj.as_ptr(), name.as_ptr()))
    }
}

/// `type(o) is list and len(o) == 0` without a C-API call.
#[inline]
pub fn is_empty_list(o: &Bound<'_, PyAny>) -> bool {
    is_exact_list(o) && unsafe { ffi::PyList_GET_SIZE(o.as_ptr()) } == 0
}
