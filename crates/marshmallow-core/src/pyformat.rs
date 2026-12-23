//! The subset of Python `str.format(**kwargs)` used by marshmallow error messages:
//! literal text, `{{`/`}}` escapes, `{name}`, `{name!r}`, `{name!s}`, and an optional
//! `:spec` which is passed to the caller. CONTRACT: signatures fixed.

/// Error raised where CPython's `str.format` would raise (KeyError for unknown names is
/// reported as `MissingKey`, malformed templates as `Malformed` → ValueError).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    MissingKey(String),
    Malformed(String),
}

/// A replacement field request handed to the resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldRef<'a> {
    pub name: &'a str,
    /// `Some('r')`, `Some('s')`, `Some('a')` or `None`.
    pub conversion: Option<char>,
    /// Format spec after `:` (empty when absent).
    pub spec: &'a str,
}

/// Render `template`, calling `resolve` for every replacement field. `resolve` returns
/// `None` for an unknown key.
///
/// Port of CPython 3.12 `Objects/stringlib/unicode_format.h` (`MarkupIterator_next`,
/// `parse_field`, `get_field_object`, `build_string`) for a call with keyword arguments
/// only. Fields are processed left to right and the first error wins, as in CPython:
///
/// * positional fields (`{}`, `{0}`, `{١}` …) → `MissingKey` (CPython: `IndexError`);
///   an index too large for `Py_ssize_t` → `Malformed` ("Too many decimal digits");
/// * unknown keyword → `MissingKey(first part of the field name)` (CPython: `KeyError`);
/// * `name` handed to `resolve` is the full field name text, including any
///   `.attr`/`[key]` tail, which the resolver must interpret (the tail's *syntax* is
///   validated here: CPython's `FieldNameIterator` ValueErrors → `Malformed`, raised
///   after confirming the first part exists; CPython would interleave these with the
///   attribute look-ups, i.e. an `AttributeError` on an earlier part wins there);
/// * conversions other than `r`/`s`/`a` → `Malformed` (checked after the lookup);
/// * a format spec containing `{...}` is itself expanded first (max recursion depth 2,
///   as CPython); in that case `resolve` is first probed with an empty spec to establish
///   that the key exists (CPython performs the lookup before expanding the spec).
pub fn format<F>(template: &str, resolve: F) -> Result<String, FormatError>
where
    F: FnMut(FieldRef<'_>) -> Option<String>,
{
    let mut resolve = resolve;
    build_string(template, 2, &mut resolve)
}

fn malformed(msg: &str) -> FormatError {
    FormatError::Malformed(msg.to_string())
}

struct Field<'a> {
    name: &'a str,
    conversion: Option<char>,
    spec: &'a str,
    spec_needs_expanding: bool,
}

/// `parse_field`: `s` starts right after the opening `{`. Returns the field and the
/// number of bytes consumed (including the closing `}`).
fn parse_field(s: &str) -> Result<(Field<'_>, usize), FormatError> {
    let mut it = s.char_indices().peekable();
    let mut c: Option<char> = None;
    let mut name_end = s.len();
    let mut pos_after = s.len();
    while let Some((i, ch)) = it.next() {
        c = Some(ch);
        match ch {
            '{' => return Err(malformed("unexpected '{' in field name")),
            '[' => {
                // skip to the next ']' (not consuming it)
                while let Some(&(_, nc)) = it.peek() {
                    if nc == ']' {
                        break;
                    }
                    it.next();
                }
                continue;
            }
            '}' | ':' | '!' => {
                name_end = i;
                pos_after = i + ch.len_utf8();
                break;
            }
            _ => continue,
        }
    }
    let terminated = matches!(c, Some('}' | ':' | '!')) && name_end != s.len();
    if !terminated {
        // Loop ran to the end without a terminator.
        return Err(malformed("expected '}' before end of string"));
    }
    let name = &s[..name_end];
    let term = c.expect("terminated");
    if term == '}' {
        return Ok((
            Field {
                name,
                conversion: None,
                spec: "",
                spec_needs_expanding: false,
            },
            pos_after,
        ));
    }
    let mut p = pos_after;
    let mut conversion = None;
    if term == '!' {
        let rest = &s[p..];
        let Some(conv) = rest.chars().next() else {
            return Err(malformed(
                "end of string while looking for conversion specifier",
            ));
        };
        conversion = Some(conv);
        p += conv.len_utf8();
        if let Some(nc) = s[p..].chars().next() {
            p += nc.len_utf8();
            if nc == '}' {
                return Ok((
                    Field {
                        name,
                        conversion,
                        spec: "",
                        spec_needs_expanding: false,
                    },
                    p,
                ));
            }
            if nc != ':' {
                return Err(malformed("expected ':' after conversion specifier"));
            }
        }
    }
    let spec_start = p;
    let mut count = 1;
    let mut needs = false;
    for (i, ch) in s[spec_start..].char_indices() {
        match ch {
            '{' => {
                needs = true;
                count += 1;
            }
            '}' => {
                count -= 1;
                if count == 0 {
                    let end = spec_start + i;
                    return Ok((
                        Field {
                            name,
                            conversion,
                            spec: &s[spec_start..end],
                            spec_needs_expanding: needs,
                        },
                        end + 1,
                    ));
                }
            }
            _ => {}
        }
    }
    Err(malformed("unmatched '{' in format spec"))
}

/// Classify the first part of a field name (`field_name_split` / `get_integer`).
/// `Ok(true)` = positional, `Ok(false)` = keyword.
fn is_positional(first: &str) -> Result<bool, FormatError> {
    if first.is_empty() {
        return Ok(true);
    }
    let mut acc: i64 = 0;
    for ch in first.chars() {
        let Some(d) = crate::pyunicode::decimal_value(ch) else {
            return Ok(false);
        };
        let d = d as i64;
        if acc > (i64::MAX - d) / 10 {
            // CPython keeps scanning only digits; any later non-digit would make it a
            // keyword, but get_integer raises as soon as it overflows.
            return Err(malformed("Too many decimal digits in format string"));
        }
        acc = acc * 10 + d;
    }
    Ok(true)
}

/// `FieldNameIterator` syntax check of the `.attr` / `[key]` tail. `Ok(false)` for the
/// ValueErrors CPython raises while iterating ("Empty attribute", "Missing ']'",
/// "Only '.' or '[' may follow ']'", "Too many decimal digits").
fn valid_tail(rest: &str) -> Result<bool, FormatError> {
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '.' => {
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                if start == i {
                    return Ok(false);
                }
            }
            '[' => {
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                if i >= chars.len() {
                    return Ok(false);
                }
                let item: String = chars[start..i].iter().collect();
                i += 1;
                if item.is_empty() {
                    return Ok(false);
                }
                if is_positional(&item).is_err() {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn build_string<F>(template: &str, depth: i32, resolve: &mut F) -> Result<String, FormatError>
where
    F: FnMut(FieldRef<'_>) -> Option<String>,
{
    if depth <= 0 {
        return Err(malformed("Max string recursion exceeded"));
    }
    let mut out = String::with_capacity(template.len() + 16);
    let b = template.as_bytes();
    let mut i = 0;
    let n = b.len();
    while i < n {
        // literal text up to the first brace
        let start = i;
        while i < n && b[i] != b'{' && b[i] != b'}' {
            i += 1;
        }
        out.push_str(&template[start..i]);
        if i >= n {
            break;
        }
        let c = b[i];
        i += 1;
        let at_end = i >= n;
        if c == b'}' && (at_end || b[i] != b'}') {
            return Err(malformed("Single '}' encountered in format string"));
        }
        if at_end && c == b'{' {
            return Err(malformed("Single '{' encountered in format string"));
        }
        if b[i] == c {
            out.push(c as char);
            i += 1;
            continue;
        }
        // markup: c == '{'
        let (field, used) = parse_field(&template[i..])?;
        i += used;
        render_field(&field, depth, resolve, &mut out)?;
    }
    Ok(out)
}

fn render_field<F>(
    field: &Field<'_>,
    depth: i32,
    resolve: &mut F,
    out: &mut String,
) -> Result<(), FormatError>
where
    F: FnMut(FieldRef<'_>) -> Option<String>,
{
    let first_end = field.name.find(['.', '[']).unwrap_or(field.name.len());
    let first = &field.name[..first_end];
    if is_positional(first)? {
        return Err(FormatError::MissingKey(first.to_string()));
    }
    let rest = &field.name[first_end..];
    if !rest.is_empty() && !valid_tail(rest)? {
        // CPython looks the first part up (KeyError) before iterating the tail.
        let probe = FieldRef {
            name: first,
            conversion: None,
            spec: "",
        };
        if resolve(probe).is_none() {
            return Err(FormatError::MissingKey(first.to_string()));
        }
        return Err(malformed("invalid attribute/index syntax in format field"));
    }
    let conv_ok = matches!(field.conversion, None | Some('r' | 's' | 'a'));
    if !conv_ok || field.spec_needs_expanding {
        // Establish that the key exists before raising for the conversion / expanding.
        let probe = FieldRef {
            name: field.name,
            conversion: None,
            spec: "",
        };
        if resolve(probe).is_none() {
            return Err(FormatError::MissingKey(first.to_string()));
        }
        if !conv_ok {
            return Err(FormatError::Malformed(format!(
                "Unknown conversion specifier {}",
                field.conversion.expect("some")
            )));
        }
    }
    let expanded;
    let spec = if field.spec_needs_expanding {
        expanded = build_string(field.spec, depth - 1, resolve)?;
        expanded.as_str()
    } else {
        field.spec
    };
    match resolve(FieldRef {
        name: field.name,
        conversion: field.conversion,
        spec,
    }) {
        Some(v) => {
            out.push_str(&v);
            Ok(())
        }
        None => Err(FormatError::MissingKey(first.to_string())),
    }
}

/// Fast check: does `template` contain any `{`/`}` at all (so formatting can be skipped)?
pub fn has_fields(template: &str) -> bool {
    template.bytes().any(|b| b == b'{' || b == b'}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(t: &str) -> Result<String, FormatError> {
        format(t, |f| match f.name {
            "b" => Some(match (f.conversion, f.spec) {
                (Some('r'), _) => "'B'".to_string(),
                (_, "") => "B".to_string(),
                (_, spec) => format!("B<{spec}>"),
            }),
            "c" => Some("3".to_string()),
            _ => None,
        })
    }

    #[test]
    fn cases() {
        use FormatError::*;
        assert_eq!(fmt("x {b} y"), Ok("x B y".into()));
        assert_eq!(fmt("{{b}}"), Ok("{b}".into()));
        assert_eq!(fmt("{b!r}"), Ok("'B'".into()));
        assert_eq!(fmt("{b:>5}"), Ok("B<>5>".into()));
        assert_eq!(fmt("{b:{c}}"), Ok("B<3>".into()));
        assert!(matches!(fmt("{a!x}"), Err(MissingKey(k)) if k == "a"));
        assert!(matches!(fmt("{b!x}"), Err(Malformed(_))));
        assert!(matches!(fmt("{b!}"), Err(Malformed(_))));
        assert!(matches!(fmt("{b!rx}"), Err(Malformed(_))));
        assert!(matches!(fmt("{b:{c:{c}}}"), Err(Malformed(_))));
        assert!(matches!(fmt("{}"), Err(MissingKey(_))));
        assert!(matches!(fmt("{0}"), Err(MissingKey(_))));
        assert!(matches!(fmt("{9999999999999999999}"), Err(Malformed(_))));
        assert!(matches!(fmt("}{b}"), Err(Malformed(_))));
        assert!(matches!(fmt("{b}}"), Err(Malformed(_))));
        assert!(matches!(fmt("{b}{"), Err(Malformed(_))));
        assert!(matches!(fmt("{b[}"), Err(Malformed(_))));
        assert!(matches!(fmt("{missing} }"), Err(MissingKey(_))));
        assert_eq!(fmt("{b:}"), Ok("B".into()));
        assert!(matches!(fmt("{ b }"), Err(MissingKey(k)) if k == " b "));
    }
}
