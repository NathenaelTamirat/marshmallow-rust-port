//! Execution counters exposed as `marshmallow._native.stats()` so tests can prove which
//! path ran.

use std::sync::atomic::{AtomicU64, Ordering};

pub static NATIVE_DUMPS: AtomicU64 = AtomicU64::new(0);
pub static NATIVE_LOADS: AtomicU64 = AtomicU64::new(0);
pub static NATIVE_VALIDATES: AtomicU64 = AtomicU64::new(0);
pub static NATIVE_NESTED: AtomicU64 = AtomicU64::new(0);
pub static PY_FALLBACK: AtomicU64 = AtomicU64::new(0);
pub static CUSTOM_FIELD_CALLS: AtomicU64 = AtomicU64::new(0);
pub static PY_VALIDATOR_CALLS: AtomicU64 = AtomicU64::new(0);
pub static PLAN_COMPILES: AtomicU64 = AtomicU64::new(0);
/// Top-level calls run on the Python path because their schema class was new (engine.rs tiering).
pub static FIRST_USE_PYTHON: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn inc(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

pub fn all() -> Vec<(&'static str, u64)> {
    vec![
        ("native_dumps", NATIVE_DUMPS.load(Ordering::Relaxed)),
        ("native_loads", NATIVE_LOADS.load(Ordering::Relaxed)),
        ("native_validates", NATIVE_VALIDATES.load(Ordering::Relaxed)),
        ("native_nested", NATIVE_NESTED.load(Ordering::Relaxed)),
        ("python_fallback", PY_FALLBACK.load(Ordering::Relaxed)),
        ("first_use_python", FIRST_USE_PYTHON.load(Ordering::Relaxed)),
        (
            "custom_field_calls",
            CUSTOM_FIELD_CALLS.load(Ordering::Relaxed),
        ),
        (
            "python_validator_calls",
            PY_VALIDATOR_CALLS.load(Ordering::Relaxed),
        ),
        ("plan_compiles", PLAN_COMPILES.load(Ordering::Relaxed)),
        (
            "plan_invalidations",
            crate::watch::INVALIDATIONS.load(Ordering::Relaxed),
        ),
        (
            "shared_generation",
            crate::watch::SHARED_GEN.load(Ordering::Relaxed),
        ),
    ]
}

pub fn reset() {
    for c in [
        &NATIVE_DUMPS,
        &NATIVE_LOADS,
        &NATIVE_VALIDATES,
        &NATIVE_NESTED,
        &PY_FALLBACK,
        &FIRST_USE_PYTHON,
        &CUSTOM_FIELD_CALLS,
        &PY_VALIDATOR_CALLS,
        &PLAN_COMPILES,
        &crate::watch::INVALIDATIONS,
    ] {
        c.store(0, Ordering::Relaxed);
    }
}
