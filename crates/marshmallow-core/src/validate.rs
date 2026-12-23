//! Reference: `marshmallow.validate.URL.__call__` and `marshmallow.validate.Email.__call__`
//! (regexes built with `re.IGNORECASE` / `re.UNICODE`, `\Z` anchors, `_UNICODE_LETTERS = "\u00a1-\uffff"`).
//! CONTRACT: signatures fixed. Regexes must be compiled once (e.g. `std::sync::OnceLock`).
//!
//! The Rust regexes are generated (`tools/gen_tables.py` → `generated.rs`) from the
//! *compiled* CPython patterns: every single-character atom is replaced by an explicit
//! code-point class holding exactly the characters CPython's `re` matches for it under
//! `IGNORECASE` (e.g. `[a-z]` also matches `İ ı ſ K`), and `\w`, `\d`, `\S` use CPython's
//! Unicode 15.0 definitions rather than the Rust crate's. `^`/`\Z` become `\A`/`\z`.
//! `re.search` on a `^`-anchored pattern and `re.match` are both "anchored at 0".

use regex::{Regex, RegexBuilder};
use std::sync::OnceLock;

use crate::generated as g;

fn build(pattern: &str, anchored: bool) -> Regex {
    let p = if anchored {
        format!(r"\A(?:{})", pattern)
    } else {
        pattern.to_string()
    };
    RegexBuilder::new(&p)
        .size_limit(256 << 20)
        .dfa_size_limit(64 << 20)
        .build()
        .expect("generated regex must compile")
}

/// `URL._regex(relative=, absolute=, require_tld=)` (memoized per key, like `RegexMemoizer`).
fn url_regex(relative: bool, absolute: bool, require_tld: bool) -> &'static Regex {
    static CELLS: [OnceLock<Regex>; 8] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    let idx = (relative as usize) << 2 | (absolute as usize) << 1 | require_tld as usize;
    CELLS[idx].get_or_init(|| {
        let pat = match (relative, absolute, require_tld) {
            (false, true, false) => g::URL_RE_NOREL_ABS_NOTLD,
            (false, true, true) => g::URL_RE_NOREL_ABS_TLD,
            (true, false, false) => g::URL_RE_REL_NOABS_NOTLD,
            (true, false, true) => g::URL_RE_REL_NOABS_TLD,
            (true, true, false) => g::URL_RE_REL_ABS_NOTLD,
            (true, true, true) => g::URL_RE_REL_ABS_TLD,
            // URL.__init__ raises ValueError for relative=False, absolute=False; this
            // combination never reaches __call__. Fall back to the absolute-only regex.
            (false, false, false) => g::URL_RE_NOREL_ABS_NOTLD,
            (false, false, true) => g::URL_RE_NOREL_ABS_TLD,
        };
        // The patterns start with `^`; `re.search` therefore only matches at 0.
        build(pat, false)
    })
}

/// Returns `true` iff `marshmallow.validate.URL(relative=, absolute=, schemes=, require_tld=)(value)`
/// would NOT raise. `schemes` are already lower-cased (as the validator stores them).
/// Includes the `file:///` → `file://localhost/` rewrite and the scheme check.
pub fn url_is_valid(
    value: &str,
    relative: bool,
    absolute: bool,
    schemes: &[&str],
    require_tld: bool,
) -> bool {
    if value.is_empty() {
        return false;
    }
    let mut scheme: Option<String> = None;
    if let Some((head, _)) = value.split_once("://") {
        let s = head.to_lowercase();
        if !schemes.iter().any(|x| *x == s) {
            return false;
        }
        scheme = Some(s);
    }
    let regex = url_regex(relative, absolute, require_tld);
    if scheme.as_deref() == Some("file") && value.to_lowercase().starts_with("file:///") {
        // value[8:] — code-point slice; the first 8 code points are ASCII here because
        // the scheme lower-cased to exactly "file" and is followed by ":///".
        let rest: String = value.chars().skip(8).collect();
        regex.is_match(&format!("file://localhost/{}", rest))
    } else {
        regex.is_match(value)
    }
}

/// Default schemes of `validate.URL`.
pub const DEFAULT_URL_SCHEMES: [&str; 4] = ["http", "https", "ftp", "ftps"];

fn email_user_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| build(g::EMAIL_USER_RE, true))
}

fn email_domain_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| build(g::EMAIL_DOMAIN_RE, true))
}

/// Returns `true` iff `marshmallow.validate.Email()(value)` would NOT raise.
pub fn email_is_valid(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let Some((user, domain)) = value.rsplit_once('@') else {
        return false;
    };
    if !email_user_regex().is_match(user) {
        return false;
    }
    if domain != "localhost" && !email_domain_regex().is_match(domain) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let s = &DEFAULT_URL_SCHEMES;
        assert!(url_is_valid("http://example.org", false, true, s, true));
        assert!(url_is_valid(
            "https://example.org/path?q=1#f",
            false,
            true,
            s,
            true
        ));
        assert!(!url_is_valid(
            "http://localhost:8000\n",
            false,
            true,
            s,
            true
        ));
        assert!(url_is_valid("http://localhost:8000", false, true, s, true));
        assert!(!url_is_valid("http://example", false, true, s, true));
        assert!(url_is_valid("http://example", false, true, s, false));
        assert!(url_is_valid("/foo/bar", true, true, s, true));
        assert!(!url_is_valid("/foo/bar", false, true, s, true));
        assert!(url_is_valid("file:///tmp/x", false, true, &["file"], true));
        assert!(!url_is_valid("gopher://x.org", false, true, s, true));
        assert!(!url_is_valid("", true, true, s, true));
    }

    #[test]
    fn emails() {
        assert!(email_is_valid("niceandsimple@example.com"));
        assert!(email_is_valid("user@localhost"));
        assert!(!email_is_valid("\"much.more unusual\"@example.com"));
        assert!(email_is_valid("\"much.more\"@example.com"));
        assert!(email_is_valid("user@[192.168.0.1]"));
        assert!(!email_is_valid("user@[256.0.0.1]"));
        assert!(!email_is_valid("a\"b(c)d,e:f;g<h>i[j\\k]l@example.com"));
        assert!(!email_is_valid("user@example.com\n"));
        assert!(email_is_valid("ü@example.com"));
        // combining mark: Python \w rejects (Mn is not alnum), Rust's \w would accept.
        assert!(!email_is_valid("e\u{301}@example.com"));
    }
}
