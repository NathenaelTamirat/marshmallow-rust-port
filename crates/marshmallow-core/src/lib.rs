//! # marshmallow-core
//!
//! Python-independent primitives shared by the pure-Rust engine (`marshmallow-rs`)
//! and the PyO3 extension (`marshmallow-py`).
//!
//! Every function here reproduces the observable behaviour of a specific CPython
//! 3.12 standard-library routine that the original marshmallow relies on. The
//! reference routine is named in each module's docs; the differential tests in
//! `tests/` (and `difftest/` at the workspace root) check them against CPython.
//!
//! ## API CONTRACT (stable – other crates depend on these exact signatures)
//!
//! * [`temporal`]  – `datetime.fromisoformat`, `date.fromisoformat`, `time.fromisoformat`,
//!   `isoformat()`, `email.utils.format_datetime`, `email.utils.parsedate_to_datetime`,
//!   timestamp conversions, C-locale `strptime`/`strftime`.
//! * [`uuid`]      – `uuid.UUID(str)` parsing and `str(UUID)`.
//! * [`ip`]        – `ipaddress` address/interface parsing and compressed/exploded text.
//! * [`validate`]  – the URL and Email regex logic from `marshmallow.validate`.
//! * [`number`]    – Python `repr(float)` and `float(str)` / `int(str)` grammars.
//! * [`errors`]    – error-message tree + `marshmallow.error_store.merge_errors` semantics.
//! * [`pyformat`]  – the subset of `str.format` used by marshmallow error messages.

#![forbid(unsafe_code)]
// `is_multiple_of` needs Rust 1.87; the workspace MSRV is 1.80.
#![allow(unknown_lints, clippy::manual_is_multiple_of)]

pub mod errors;
#[doc(hidden)]
pub mod generated;
pub mod ip;
pub mod number;
pub mod pyformat;
pub mod pyunicode;
pub mod temporal;
pub mod uuid;
pub mod validate;
