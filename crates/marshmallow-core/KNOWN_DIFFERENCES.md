# marshmallow-core: known differences & verification scope

Every public function reproduces a named CPython 3.12.13 routine. The differential
fixtures (`tests/gen_fixtures.py` → `tests/fixtures/*.jsonl`, replayed by
`tests/differential.rs`) found **no unexplained mismatches**. What is listed below is
either a deliberate, documented contract choice or a scope limit. `tests/known_differences.rs`
asserts each one.

## Contract choices (the fixed signatures cannot express CPython's behaviour)

1. **`ip::format_ip_exploded` on a scoped IPv6 address.** CPython 3.12
   `IPv6Address('fe80::1%eth0').exploded` raises `AddressValueError` (it re-parses
   `str(self)`, which contains `%scope`). A `String` cannot carry that error, so this
   function returns the exploded address bits without the scope. Use the additional
   **`ip::format_ip_exploded_checked`**, which returns `Err` in exactly that case (and is
   what the differential test checks). Interfaces are unaffected (CPython explodes
   `str(self.ip)`, dropping the scope; reproduced).
2. **`ErrorStore::new().errors` is `None`.** Python starts with `{}`. Both are falsy for
   `merge_errors`, so every subsequent store yields identical trees; callers that expose
   the raw store must render `None` as `{}`.
3. **`TemporalError::Unsupported`** is returned instead of guessing where CPython's result
   depends on the host or is not a `ValueError`:
   * `strptime`: `%Z` (CPython matches `utc`, `gmt` and the host's `time.tzname`);
     formats that define the same group twice, e.g. `%d %d`, `%c %Y` (CPython raises
     `re.error`, not `ValueError`).
   * `strftime`: `%c %x %X %s %P %+ %E* %O*`, unknown directives, a trailing `%`, an
     embedded NUL, `%Y %C %F %G` for years < 1000 (zero padding differs between libcs),
     and `%Z` on aware values (the tz name comes from the `tzinfo` object, which the
     offset-only `DateTime` does not carry). Naive `%Z` → `""` (as CPython).
   Callers must fall back to the host runtime for `Unsupported`.

## Scope notes

4. Error *kinds* are exact (`Value`/`Overflow`/`Os`, `Err(())`, `MissingKey`/`Malformed`,
   …); error *message texts* are informative and not guaranteed to be byte-identical
   to CPython's (`ip` messages follow CPython's wording; `repr()` of exotic characters
   may differ).
5. `from_timestamp`: the `Os` (gmtime `EOVERFLOW`) vs `Value` ("year … is out of range")
   boundary follows 64-bit macOS/glibc `gmtime_r`, which fail exactly when
   `tm_year = year - 1900` overflows a C `int` (measured on the reference machine:
   `6.776803619167679e16` → ValueError, `6.77680361916768e16` → OSError).
6. `strptime` `%c %x %X` use the C-locale patterns (`%a %b %d %H:%M:%S %Y`, `%m/%d/%y`,
   `%H:%M:%S`), which is what CPython uses when `LC_TIME` is not set (the default).
7. Unicode data (whitespace, decimal digits, `str.isdigit`, `re` IGNORECASE folding,
   `\w`/`\d`/`\S` in the URL/Email regexes) is **measured from CPython 3.12 (Unicode
   15.0)** by `tools/gen_tables.py`, not taken from the Rust crates. `str.lower()` of a URL
   scheme, RFC 822 tokens and strptime month/day names uses Rust's `to_lowercase` (full
   case mapping, same rules as CPython); only code points whose case mapping changed
   after Unicode 15.0 could behave differently, and those can never equal the ASCII
   names being compared.
8. `pyformat::format`: the field name passed to the resolver includes any `.attr` /
   `[key]` tail; its *syntax* is validated (CPython `FieldNameIterator` ValueErrors →
   `Malformed`, after confirming the first part exists). CPython interleaves those checks
   with the attribute look-ups, so for e.g. `{a.missing.}` it raises `AttributeError`
   first. marshmallow's built-in messages only use plain names.
9. Formatting functions (`format_iso_*`, `format_rfc822`, `strftime`, `timestamp`)
   require values that satisfy Python's invariants (`1 <= year <= 9999`, valid
   month/day, `|offset| < 24h`), as values coming from Python objects always do.

## Verification scope

See the crate-level report produced by `cargo test -p marshmallow-core -- --nocapture`
(`[differential] <name>: executed=N passed=N failed=0 skipped=S`). Skips are only the
`Unsupported` cases above (strptime `re.error`/`%Z`, strftime host-dependent directives)
and `pyformat` templates whose outcome is a non-format exception (`AttributeError`) or
needs Python's `str.__format__` spec language in the test resolver itself.
