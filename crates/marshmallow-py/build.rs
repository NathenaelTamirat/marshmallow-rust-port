//! Emits PyO3's interpreter cfgs (`Py_3_12`, `Py_3_13`, `PyPy`, `Py_GIL_DISABLED`, ...) and the
//! crate's own `ma_native` cfg, which selects whether the native engine is compiled at all.
//!
//! `ma_native` is set only for interpreters on which the engine is sound (see VERSIONS.md):
//! * CPython (not PyPy/GraalPy/RustPython): the engine reads CPython object internals;
//! * >= 3.12: plan invalidation needs dict watchers (`PyDict_AddWatcher`, new in 3.12);
//! * GIL-enabled, version-specific ABI (not free-threaded, not abi3): the engine's caches and
//!   borrowed-reference fast paths rely on the GIL serialising all Python-object access.
//!
//! Elsewhere `marshmallow._native` is a stub module with `AVAILABLE = False`, and the package
//! runs the original pure-Python implementation.

fn main() {
    pyo3_build_config::use_pyo3_cfgs();
    println!("cargo:rustc-check-cfg=cfg(ma_native)");
    let outputs = pyo3_build_config::get().build_script_outputs();
    let has = |cfg: &str| {
        let line = format!("cargo:rustc-cfg={cfg}");
        outputs.contains(&line)
    };
    let supported = has("Py_3_12")
        && !has("PyPy")
        && !has("GraalPy")
        && !has("RustPython")
        && !has("Py_GIL_DISABLED")
        && !has("Py_LIMITED_API");
    if supported {
        println!("cargo:rustc-cfg=ma_native");
    }
}
