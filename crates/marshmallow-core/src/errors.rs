//! Error-message trees with `marshmallow.error_store.merge_errors` semantics.
//! Reference: `marshmallow/error_store.py`, `marshmallow/exceptions.py`.
//! CONTRACT: types + signatures fixed.

use indexmap::IndexMap;

/// Key in an error dict: a field name / `_schema`, or a collection index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ErrorKey {
    Name(String),
    Index(usize),
}

/// The shape of `ValidationError.messages` (str | list | dict).
#[derive(Debug, Clone, PartialEq)]
pub enum ErrorMessage {
    Str(String),
    List(Vec<ErrorMessage>),
    Dict(IndexMap<ErrorKey, ErrorMessage>),
}

/// The key used for schema-level errors.
pub const SCHEMA: &str = "_schema";

impl ErrorMessage {
    /// Python truthiness (`not errors` in merge_errors): empty str/list/dict are falsy.
    pub fn is_empty(&self) -> bool {
        match self {
            ErrorMessage::Str(s) => s.is_empty(),
            ErrorMessage::List(l) => l.is_empty(),
            ErrorMessage::Dict(d) => d.is_empty(),
        }
    }
}

fn truthy(e: &Option<ErrorMessage>) -> bool {
    e.as_ref().is_some_and(|m| !m.is_empty())
}

fn schema_key() -> ErrorKey {
    ErrorKey::Name(SCHEMA.to_string())
}

/// `merge_errors(errors1, errors2)` – exact port, including which side is mutated/returned.
///
/// Python mutates and returns `errors1` (list/dict), or stores into and returns
/// `errors2[SCHEMA]`, or builds a new list. With owned values the observable result is
/// the returned tree; key order follows Python's dict insertion order (an existing key
/// keeps its position when reassigned, a new key is appended).
pub fn merge_errors(
    errors1: Option<ErrorMessage>,
    errors2: Option<ErrorMessage>,
) -> Option<ErrorMessage> {
    if !truthy(&errors1) {
        return errors2;
    }
    if !truthy(&errors2) {
        return errors1;
    }
    let (e1, e2) = (errors1.expect("truthy"), errors2.expect("truthy"));
    Some(merge_truthy(e1, e2))
}

fn merge_truthy(e1: ErrorMessage, e2: ErrorMessage) -> ErrorMessage {
    use ErrorMessage::*;
    match (e1, e2) {
        (List(mut l1), List(l2)) => {
            l1.extend(l2);
            List(l1)
        }
        (e1 @ (List(_) | Str(_)), Dict(mut d2)) => {
            // errors2[SCHEMA] = merge_errors(errors1, errors2.get(SCHEMA)); return errors2
            let key = schema_key();
            let existing = d2.get(&key).cloned();
            let merged = merge_errors(Some(e1), existing).expect("errors1 is truthy");
            d2.insert(key, merged);
            Dict(d2)
        }
        (List(mut l1), e2 @ Str(_)) => {
            l1.push(e2);
            List(l1)
        }
        (Dict(mut d1), Dict(d2)) => {
            for (key, val) in d2 {
                let new = match d1.get_mut(&key) {
                    Some(slot) => {
                        let cur = std::mem::replace(slot, ErrorMessage::Str(String::new()));
                        merge_errors(Some(cur), Some(val)).expect("non-None operand")
                    }
                    None => val,
                };
                d1.insert(key, new);
            }
            Dict(d1)
        }
        (Dict(mut d1), e2) => {
            // errors1[SCHEMA] = merge_errors(errors1.get(SCHEMA), errors2)
            let key = schema_key();
            let existing = d1.get(&key).cloned();
            let merged = merge_errors(existing, Some(e2)).expect("errors2 is truthy");
            d1.insert(key, merged);
            Dict(d1)
        }
        (e1 @ Str(_), List(l2)) => {
            let mut v = Vec::with_capacity(l2.len() + 1);
            v.push(e1);
            v.extend(l2);
            List(v)
        }
        (e1 @ Str(_), e2 @ Str(_)) => List(vec![e1, e2]),
    }
}

/// `ErrorStore` port.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ErrorStore {
    pub errors: Option<ErrorMessage>,
}

impl ErrorStore {
    pub fn new() -> Self {
        Self::default()
    }
    /// `store_error(messages, field_name=SCHEMA, index=None)`.
    ///
    /// field error  -> store/merge error messages under field name key;
    /// schema error -> if string or list, store/merge under `_schema` key,
    ///              -> if dict, store/merge with other top-level keys.
    /// (`copy_containers` is implicit: `messages` is owned.)
    pub fn store_error(&mut self, messages: ErrorMessage, field_name: &str, index: Option<usize>) {
        let mut messages = messages;
        if field_name != SCHEMA || !matches!(messages, ErrorMessage::Dict(_)) {
            let mut d = IndexMap::with_capacity(1);
            d.insert(ErrorKey::Name(field_name.to_string()), messages);
            messages = ErrorMessage::Dict(d);
        }
        if let Some(i) = index {
            let mut d = IndexMap::with_capacity(1);
            d.insert(ErrorKey::Index(i), messages);
            messages = ErrorMessage::Dict(d);
        }
        // Python starts from `{}`; `None` is equally falsy for merge_errors.
        self.errors = merge_errors(self.errors.take(), Some(messages));
    }
    pub fn has_errors(&self) -> bool {
        self.errors.as_ref().is_some_and(|e| !e.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ErrorMessage::*;

    fn s(x: &str) -> ErrorMessage {
        Str(x.into())
    }
    fn n(x: &str) -> ErrorKey {
        ErrorKey::Name(x.into())
    }
    fn d(items: Vec<(ErrorKey, ErrorMessage)>) -> ErrorMessage {
        Dict(items.into_iter().collect())
    }

    #[test]
    fn merge_matrix() {
        assert_eq!(merge_errors(None, Some(s("a"))), Some(s("a")));
        assert_eq!(merge_errors(Some(List(vec![])), Some(s("a"))), Some(s("a")));
        assert_eq!(merge_errors(Some(s("a")), Some(List(vec![]))), Some(s("a")));
        assert_eq!(
            merge_errors(Some(s("a")), Some(s("b"))),
            Some(List(vec![s("a"), s("b")]))
        );
        assert_eq!(
            merge_errors(Some(s("a")), Some(List(vec![s("b")]))),
            Some(List(vec![s("a"), s("b")]))
        );
        assert_eq!(
            merge_errors(Some(List(vec![s("a")])), Some(s("b"))),
            Some(List(vec![s("a"), s("b")]))
        );
        assert_eq!(
            merge_errors(Some(s("a")), Some(d(vec![(n("x"), s("1"))]))),
            Some(d(vec![(n("x"), s("1")), (n(SCHEMA), s("a"))]))
        );
        assert_eq!(
            merge_errors(
                Some(d(vec![(n(SCHEMA), s("z")), (n("x"), s("1"))])),
                Some(s("a"))
            ),
            Some(d(vec![
                (n(SCHEMA), List(vec![s("z"), s("a")])),
                (n("x"), s("1"))
            ]))
        );
        assert_eq!(
            merge_errors(
                Some(d(vec![(n("x"), s("1"))])),
                Some(d(vec![(n("y"), s("2")), (n("x"), s("3"))]))
            ),
            Some(d(vec![
                (n("x"), List(vec![s("1"), s("3")])),
                (n("y"), s("2"))
            ]))
        );
    }

    #[test]
    fn store() {
        let mut st = ErrorStore::new();
        assert!(!st.has_errors());
        st.store_error(List(vec![s("bad")]), "f", None);
        st.store_error(List(vec![s("worse")]), "f", Some(1));
        st.store_error(List(vec![s("schema")]), SCHEMA, None);
        st.store_error(d(vec![(n("g"), List(vec![s("x")]))]), SCHEMA, None);
        assert_eq!(
            st.errors,
            Some(d(vec![
                (n("f"), List(vec![s("bad")])),
                (
                    ErrorKey::Index(1),
                    d(vec![(n("f"), List(vec![s("worse")]))])
                ),
                (n(SCHEMA), List(vec![s("schema")])),
                (n("g"), List(vec![s("x")])),
            ]))
        );
        assert!(st.has_errors());
    }
}
