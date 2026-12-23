//! Native execution plans: compiled once per Schema instance from its Python objects and
//! cached in the engine's plan side table (`engine::get_plan`) until a watched dict changes.
//!
//! Eligibility is decided by METHOD IDENTITY: a piece of behaviour runs natively only when
//! the relevant attribute of the object's class is the exact built-in function object of
//! marshmallow (captured at import in `globals::G`) and the instance `__dict__` does not
//! shadow it. Anything else is executed by calling the Python method.

use crate::gat;
use crate::globals::G;
use crate::pyutil::*;
use crate::validators::{compile_validator, VPlan};
use crate::watch::{self, PlanFlag};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyWeakrefReference};
use pyo3::{intern, PyTraverseError, PyVisit};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

// ===================================================================== plan structures

pub struct SchemaPlan {
    pub owner: Obj,
    pub flag: Arc<PlanFlag>,
    pub shared_gen: u64,
    pub dump_ok: bool,
    pub dump_entry_ok: bool,
    pub do_load_ok: bool,
    pub load_entry_ok: bool,
    /// `_do_load` is the base method (Schema.validate may run natively)
    pub validate_ok: bool,
    pub dict_class: Option<Obj>,
    /// bound `schema.get_attribute` (passed as `accessor=` to Python-level fields)
    pub accessor: Obj,
    pub get_attribute_overridden: bool,
    pub handle_error: Option<Obj>,
    pub index_errors: bool,
    pub error_messages: Obj,
    /// `_hooks[tag]` lists present at compile time; None = tag not yet in the defaultdict
    /// (subscripted lazily at the reference's exact points, see `SchemaPlan::hook`).
    pub hooks: [Option<Obj>; 6],
    pub hooks_obj: Obj,
    pub dump_fields: Vec<DumpEntry>,
    pub load_fields: Vec<LoadEntry>,
    pub load_keys: Option<Obj>,
    pub fields: Obj,
    pub declared_fields: Obj,
    /// The `dump_fields` / `load_fields` mappings the entries were compiled from (the objects
    /// the reference's field loops iterate while the plan is valid).
    pub dump_fields_obj: Obj,
    pub load_fields_obj: Obj,
    pub reason: String,
}

impl SchemaPlan {
    /// `self._hooks[TAG]` (subscripting, hence inserting into the defaultdict, only when the
    /// tag was absent at compile time). Absent tags are always read live, which is what makes
    /// ignoring key insertions into `_hooks` sound (`watch::Filter::Hooks`).
    #[inline]
    pub fn hook<'py>(&self, py: Python<'py>, i: usize) -> PyResult<Bound<'py, PyAny>> {
        match &self.hooks[i] {
            Some(h) => Ok(h.bind(py).clone()),
            None => self.hooks_obj.bind(py).get_item(HOOK_TAGS[i]),
        }
    }

    /// True once anything the plan snapshotted may have changed (a watched dict was mutated).
    /// Checked after every point where user code may have run, so the rest of the current call
    /// reads the state the reference would read (see `hook_now`, `ser::serialize_resume`,
    /// `de::deserialize_resume`).
    #[inline]
    pub fn stale(&self) -> bool {
        !self.flag.is_valid() || self.shared_gen != watch::SHARED_GEN.load(Ordering::Relaxed)
    }

    /// `self._hooks[TAG]` as the reference evaluates it at this point of the call: from the
    /// plan while it is current, otherwise read live from the schema.
    #[inline]
    pub fn hook_now<'py>(
        &self,
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        i: usize,
    ) -> PyResult<Bound<'py, PyAny>> {
        if self.stale() {
            schema
                .getattr(intern!(py, "_hooks"))?
                .get_item(HOOK_TAGS[i])
        } else {
            self.hook(py, i)
        }
    }

    /// `self.opts.index_errors` at this point of the call.
    #[inline]
    pub fn index_errors_now(&self, py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<bool> {
        if self.stale() {
            schema
                .getattr(intern!(py, "opts"))?
                .getattr(intern!(py, "index_errors"))?
                .is_truthy()
        } else {
            Ok(self.index_errors)
        }
    }

    /// `self.<name>` for a mapping attribute (`fields`, `declared_fields`) at this point.
    #[inline]
    pub fn attr_now<'py>(
        &self,
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        name: &Bound<'py, PyString>,
        cached: &Obj,
    ) -> PyResult<Bound<'py, PyAny>> {
        if self.stale() {
            schema.getattr(name)
        } else {
            Ok(cached.bind(py).clone())
        }
    }
}

pub const H_PRE_DUMP: usize = 0;
pub const H_POST_DUMP: usize = 1;
pub const H_PRE_LOAD: usize = 2;
pub const H_POST_LOAD: usize = 3;
pub const H_VALIDATES: usize = 4;
pub const H_VALIDATES_SCHEMA: usize = 5;
pub const HOOK_TAGS: [&str; 6] = [
    "pre_dump",
    "post_dump",
    "pre_load",
    "post_load",
    "validates",
    "validates_schema",
];

pub struct DumpEntry {
    pub attr_name: Obj,
    pub out_key: Obj,
    pub fp: Arc<FieldPlan>,
    /// How `Field.serialize` fetches the value (only meaningful for `Ser::Native` with
    /// `_CHECK_ATTRIBUTE` true).
    pub getter: Getter,
}

pub struct LoadEntry {
    pub attr_name: Obj,
    pub field_name: Obj,
    /// `field_obj.attribute or attr_name`, split on "." when it is a str.
    pub target: Target,
    pub fp: Arc<FieldPlan>,
}

pub enum Target {
    Key(Obj),
    Dotted(Obj, Vec<Obj>),
    Generic(Obj),
}

pub enum KeyPath {
    Single(Obj),
    Dotted(Vec<Obj>),
    Generic(Obj),
}

pub enum Getter {
    Native(KeyPath),
    Accessor { accessor: Obj, key: Obj },
    PyGetValue { get_value: Obj },
}

pub enum Ser {
    /// `Field.serialize`; `get_value` = Some(bound) when `Field.get_value` is overridden.
    Native {
        check_attribute: bool,
        get_value: Option<Obj>,
        dump_default: Obj,
        default_callable: bool,
    },
    Py(Obj),
}

pub enum ValidateMissing {
    Std,
    NullOnly,
    Py(Obj),
}

pub enum Validation {
    None,
    Native {
        list: Obj,
        compiled: Vec<(Obj, VPlan)>,
    },
    Py(Obj),
}

pub enum De {
    Native {
        validate_missing: ValidateMissing,
        required: bool,
        allow_none: bool,
        load_default: Obj,
        load_default_callable: bool,
        pre_load: Obj,
        post_load: Obj,
        validation: Validation,
    },
    Py(Obj),
}

pub enum NumFormat {
    Int,
    Float,
    Call(Obj),
    Decimal {
        places: Option<Obj>,
        rounding: Obj,
        allow_nan: bool,
    },
    Py(Obj),
}

pub enum ToStr {
    Str,
    DecimalF,
    Py(Obj),
}

pub enum NumValidated {
    Number,
    Integer { strict: bool },
    Float { allow_nan_is_false: bool },
    Decimal { allow_nan: bool },
    Py(Obj),
}

pub enum TempSerFn {
    /// `dt.datetime.isoformat` / `dt.date.isoformat` / `dt.time.isoformat`
    Iso(u8),
    Rfc,
    Timestamp,
    TimestampMs,
    Call(Obj),
    Strftime(Obj),
}

pub enum TempDeFn {
    /// `dt.datetime.fromisoformat` / `dt.time.fromisoformat` / `dt.date.fromisoformat`
    Iso(u8),
    Rfc,
    Timestamp,
    TimestampMs,
    Call(Obj),
    Strptime {
        fmt: Obj,
        which: u8,
    }, // 0 datetime, 1 time, 2 date
    MakePy {
        func: Obj,
        fmt: Obj,
    },
}

pub enum Awareness {
    None,
    Naive { timezone: Obj, awareness: Obj },
    Aware { default_tz: Obj, awareness: Obj },
}

pub struct NestedP {
    pub field: Obj,
    pub resolved: Option<Obj>,
    pub many: Obj,
    pub unknown: Obj,
}

pub enum SerKind {
    Raw,
    String,
    Uuid,
    Number {
        format: NumFormat,
        to_string: ToStr,
        as_string: bool,
    },
    Temporal {
        f: TempSerFn,
    },
    TimeDelta {
        unit: Obj,
        unit_i: Option<i64>,
    },
    Mapping {
        mapping_type: Option<Obj>,
        key: Option<Arc<FieldPlan>>,
        value: Option<Arc<FieldPlan>>,
        any_field: bool,
    },
    List(Arc<FieldPlan>),
    Tuple {
        fields: Vec<Arc<FieldPlan>>,
        list: Obj,
    },
    Nested(NestedP),
    Pluck {
        nested: NestedP,
        field_name: Obj,
        many: bool,
    },
    Ip {
        exploded: bool,
    },
    Enum {
        by_value: bool,
        inner: Arc<FieldPlan>,
    },
    Method(Option<Obj>),
    Function(Obj),
    Constant(Obj),
    Py(Obj),
}

pub enum IpCls {
    V4,
    V6,
    Any,
    Call(Obj),
}

pub enum DeKind {
    Raw,
    String,
    Uuid {
        validated: Option<Obj>,
    },
    Number {
        validated: NumValidated,
        format: NumFormat,
    },
    Boolean {
        truthy: Obj,
        falsy: Obj,
    },
    Temporal {
        obj_type: Obj,
        obj_type_name: Obj,
        f: TempDeFn,
        awareness: Awareness,
    },
    TimeDelta {
        precision: Obj,
    },
    Mapping {
        mapping_type: Option<Obj>,
        key: Option<Arc<FieldPlan>>,
        value: Option<Arc<FieldPlan>>,
        any_field: bool,
    },
    List(Arc<FieldPlan>),
    Tuple {
        fields: Vec<Arc<FieldPlan>>,
        list: Obj,
        validate_length: Option<VPlan>,
        validate_length_obj: Obj,
    },
    Nested(NestedP),
    Pluck {
        nested: NestedP,
        field_name: Obj,
        many: bool,
    },
    Ip(IpCls),
    IpIface(Obj),
    Enum {
        enum_cls: Obj,
        by_value: bool,
        inner: Arc<FieldPlan>,
        choices_text: Obj,
    },
    Method(Option<Obj>),
    Function {
        func: Obj,
        truthy: bool,
    },
    Constant(Obj),
    Py(Obj),
}

pub struct FieldPlan {
    pub field: Obj,
    pub ser: Ser,
    pub ser_kind: SerKind,
    pub de: De,
    pub de_kind: DeKind,
    pub make_error: Option<Obj>,
    pub error_messages: Obj,
}

// ===================================================================== traversal (GC)

pub trait Trace {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError>;
}

impl Trace for Obj {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        v.call(self)
    }
}
impl<T: Trace> Trace for Option<T> {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        if let Some(x) = self {
            x.trace(v)?;
        }
        Ok(())
    }
}
impl<T: Trace> Trace for Vec<T> {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        for x in self {
            x.trace(v)?;
        }
        Ok(())
    }
}
// A FieldPlan is shared (Arc) between the dump and load entries and between parents that
// reference the same inner field object. The GC must see each strong reference held by the
// plan exactly once (over-visiting corrupts CPython's gc_refs accounting), so shared nodes
// are visited only the first time they are reached during one `__traverse__` call.
thread_local! {
    static VISITED: std::cell::RefCell<std::collections::HashSet<usize>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

impl<T: Trace> Trace for Arc<T> {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        let first = VISITED.with(|s| {
            s.borrow_mut()
                .insert(Arc::as_ptr(self) as *const () as usize)
        });
        if first {
            (**self).trace(v)
        } else {
            Ok(())
        }
    }
}

impl Trace for KeyPath {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            KeyPath::Single(o) | KeyPath::Generic(o) => o.trace(v),
            KeyPath::Dotted(p) => p.trace(v),
        }
    }
}
impl Trace for Target {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            Target::Key(o) | Target::Generic(o) => o.trace(v),
            Target::Dotted(o, p) => {
                o.trace(v)?;
                p.trace(v)
            }
        }
    }
}
impl Trace for Getter {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            Getter::Native(k) => k.trace(v),
            Getter::Accessor { accessor, key } => {
                accessor.trace(v)?;
                key.trace(v)
            }
            Getter::PyGetValue { get_value } => get_value.trace(v),
        }
    }
}
impl Trace for NumFormat {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            NumFormat::Call(o) | NumFormat::Py(o) => o.trace(v),
            NumFormat::Decimal {
                places, rounding, ..
            } => {
                places.trace(v)?;
                rounding.trace(v)
            }
            _ => Ok(()),
        }
    }
}
impl Trace for NestedP {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        self.field.trace(v)?;
        self.resolved.trace(v)?;
        self.many.trace(v)?;
        self.unknown.trace(v)
    }
}
impl Trace for SerKind {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            SerKind::Number {
                format, to_string, ..
            } => {
                format.trace(v)?;
                if let ToStr::Py(o) = to_string {
                    o.trace(v)?;
                }
                Ok(())
            }
            SerKind::Temporal {
                f: TempSerFn::Call(o) | TempSerFn::Strftime(o),
            } => o.trace(v),
            SerKind::TimeDelta { unit, .. } => unit.trace(v),
            SerKind::Mapping {
                mapping_type,
                key,
                value,
                ..
            } => {
                mapping_type.trace(v)?;
                key.trace(v)?;
                value.trace(v)
            }
            SerKind::List(i) => i.trace(v),
            SerKind::Tuple { fields, list } => {
                fields.trace(v)?;
                list.trace(v)
            }
            SerKind::Nested(n) => n.trace(v),
            SerKind::Pluck {
                nested, field_name, ..
            } => {
                nested.trace(v)?;
                field_name.trace(v)
            }
            SerKind::Enum { inner, .. } => inner.trace(v),
            SerKind::Method(o) => o.trace(v),
            SerKind::Function(o) | SerKind::Constant(o) | SerKind::Py(o) => o.trace(v),
            _ => Ok(()),
        }
    }
}
impl Trace for DeKind {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        match self {
            DeKind::Uuid { validated } => validated.trace(v),
            DeKind::Number { validated, format } => {
                if let NumValidated::Py(o) = validated {
                    o.trace(v)?;
                }
                format.trace(v)
            }
            DeKind::Boolean { truthy, falsy } => {
                truthy.trace(v)?;
                falsy.trace(v)
            }
            DeKind::Temporal {
                obj_type,
                obj_type_name,
                f,
                awareness,
            } => {
                obj_type.trace(v)?;
                obj_type_name.trace(v)?;
                match f {
                    TempDeFn::Call(o) => o.trace(v)?,
                    TempDeFn::Strptime { fmt, .. } => fmt.trace(v)?,
                    TempDeFn::MakePy { func, fmt } => {
                        func.trace(v)?;
                        fmt.trace(v)?
                    }
                    _ => {}
                }
                match awareness {
                    Awareness::None => Ok(()),
                    Awareness::Naive {
                        timezone,
                        awareness,
                    } => {
                        timezone.trace(v)?;
                        awareness.trace(v)
                    }
                    Awareness::Aware {
                        default_tz,
                        awareness,
                    } => {
                        default_tz.trace(v)?;
                        awareness.trace(v)
                    }
                }
            }
            DeKind::TimeDelta { precision } => precision.trace(v),
            DeKind::Mapping {
                mapping_type,
                key,
                value,
                ..
            } => {
                mapping_type.trace(v)?;
                key.trace(v)?;
                value.trace(v)
            }
            DeKind::List(i) => i.trace(v),
            DeKind::Tuple {
                fields,
                list,
                validate_length,
                validate_length_obj,
            } => {
                fields.trace(v)?;
                list.trace(v)?;
                validate_length.trace(v)?;
                validate_length_obj.trace(v)
            }
            DeKind::Nested(n) => n.trace(v),
            DeKind::Pluck {
                nested, field_name, ..
            } => {
                nested.trace(v)?;
                field_name.trace(v)
            }
            DeKind::Ip(IpCls::Call(o)) => o.trace(v),
            DeKind::IpIface(o) => o.trace(v),
            DeKind::Enum {
                enum_cls,
                inner,
                choices_text,
                ..
            } => {
                enum_cls.trace(v)?;
                inner.trace(v)?;
                choices_text.trace(v)
            }
            DeKind::Method(o) => o.trace(v),
            DeKind::Function { func, .. } => func.trace(v),
            DeKind::Constant(o) | DeKind::Py(o) => o.trace(v),
            _ => Ok(()),
        }
    }
}
impl Trace for FieldPlan {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        self.field.trace(v)?;
        match &self.ser {
            Ser::Native {
                get_value,
                dump_default,
                ..
            } => {
                get_value.trace(v)?;
                dump_default.trace(v)?;
            }
            Ser::Py(o) => o.trace(v)?,
        }
        self.ser_kind.trace(v)?;
        match &self.de {
            De::Native {
                validate_missing,
                load_default,
                pre_load,
                post_load,
                validation,
                ..
            } => {
                if let ValidateMissing::Py(o) = validate_missing {
                    o.trace(v)?;
                }
                load_default.trace(v)?;
                pre_load.trace(v)?;
                post_load.trace(v)?;
                match validation {
                    Validation::None => {}
                    Validation::Native { list, compiled } => {
                        list.trace(v)?;
                        for (o, p) in compiled {
                            o.trace(v)?;
                            p.trace(v)?;
                        }
                    }
                    Validation::Py(o) => o.trace(v)?,
                }
            }
            De::Py(o) => o.trace(v)?,
        }
        self.de_kind.trace(v)?;
        self.make_error.trace(v)?;
        self.error_messages.trace(v)
    }
}
impl Trace for SchemaPlan {
    fn trace(&self, v: &PyVisit<'_>) -> Result<(), PyTraverseError> {
        self.owner.trace(v)?;
        self.dict_class.trace(v)?;
        self.accessor.trace(v)?;
        self.handle_error.trace(v)?;
        self.error_messages.trace(v)?;
        for h in &self.hooks {
            h.trace(v)?;
        }
        self.hooks_obj.trace(v)?;
        for d in &self.dump_fields {
            d.attr_name.trace(v)?;
            d.out_key.trace(v)?;
            d.fp.trace(v)?;
            d.getter.trace(v)?;
        }
        for l in &self.load_fields {
            l.attr_name.trace(v)?;
            l.field_name.trace(v)?;
            l.target.trace(v)?;
            l.fp.trace(v)?;
        }
        self.load_keys.trace(v)?;
        self.fields.trace(v)?;
        self.declared_fields.trace(v)?;
        self.dump_fields_obj.trace(v)?;
        self.load_fields_obj.trace(v)
    }
}

/// Python wrapper of a compiled plan (an entry of the side table in `engine.rs`).
#[pyclass(frozen, module = "marshmallow._native", name = "SchemaPlan")]
pub struct PlanObj {
    pub plan: SchemaPlan,
}

#[pymethods]
impl PlanObj {
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        VISITED.with(|s| s.borrow_mut().clear());
        let r = self.plan.trace(&visit);
        VISITED.with(|s| s.borrow_mut().clear());
        r
    }
    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }
    fn __reduce__(&self, py: Python<'_>) -> PyResult<(Obj, ())> {
        // Plans are caches; unpickling yields "no plan" (it is recompiled on first use).
        Ok((
            py.import("builtins")?
                .getattr("type")?
                .call1((py.None(),))?
                .unbind(),
            (),
        ))
    }
    fn __repr__(&self) -> String {
        format!(
            "<marshmallow._native.SchemaPlan dump_fields={} load_fields={} valid={}>",
            self.plan.dump_fields.len(),
            self.plan.load_fields.len(),
            self.plan.flag.is_valid()
        )
    }
}

// ===================================================================== class info caches

const FIELD_METHODS: [&str; 17] = [
    "serialize",
    "deserialize",
    "get_value",
    "_validate_missing",
    "make_error",
    "_validate",
    "_validate_all",
    "_serialize",
    "_deserialize",
    "_validated",
    "_format_num",
    "_to_string",
    "_make_object_from_format",
    "schema",
    "_test_collection",
    "_load",
    "_field_data_key",
];
const M_SERIALIZE: usize = 0;
const M_DESERIALIZE: usize = 1;
const M_GET_VALUE: usize = 2;
const M_VALIDATE_MISSING: usize = 3;
const M_MAKE_ERROR: usize = 4;
const M_VALIDATE: usize = 5;
const M_VALIDATE_ALL: usize = 6;
const M__SERIALIZE: usize = 7;
const M__DESERIALIZE: usize = 8;
const M_VALIDATED: usize = 9;
const M_FORMAT_NUM: usize = 10;
const M_TO_STRING: usize = 11;
const M_MAKE_OBJ: usize = 12;
const M_SCHEMA: usize = 13;
const M_TEST_COLLECTION: usize = 14;
const M_LOAD: usize = 15;
const M_FDK: usize = 16;

const SCHEMA_METHODS: [&str; 14] = [
    "dump",
    "load",
    "_do_load",
    "_serialize",
    "_deserialize",
    "_invoke_dump_processors",
    "_invoke_load_processors",
    "_invoke_field_validators",
    "_invoke_schema_validators",
    "_invoke_processors",
    "_run_validator",
    "_call_and_store",
    "get_attribute",
    "handle_error",
];

/// Class-level attribute identities of a field/schema/validator class.
///
/// Holds NO strong reference to the class or its attributes (a global cache must not keep user
/// classes alive): the class is tracked through a weak reference (an entry whose class died, or
/// whose address was reused by a new class, is never returned), and attributes are kept only as
/// addresses, which are compared against the engine's own long-lived builtins (held by `G` since
/// `_init`). Such a builtin was alive whenever an attribute was looked up, so an address match
/// means the attribute *is* that builtin — a freed attribute's address cannot alias one.
struct ClassInfo {
    ty: Py<PyWeakrefReference>,
    attrs: Vec<usize>,
    /// Instances compute attribute values dynamically (see `class_is_dynamic`): a plan must not
    /// snapshot them, and compiling must not even read them (reads can be observable).
    dynamic: bool,
}

impl ClassInfo {
    fn is_for(&self, py: Python<'_>, ty: &Bound<'_, PyAny>) -> bool {
        matches!(self.ty.bind(py).upgrade(), Some(t) if t.as_ptr() == ty.as_ptr())
    }
}

struct Caches {
    gen: u64,
    field: AddrMap<Arc<ClassInfo>>,
    schema: AddrMap<Arc<ClassInfo>>,
    validator: AddrMap<Arc<ClassInfo>>,
}

static CACHES: Mutex<Option<Caches>> = Mutex::new(None);

/// Instance attributes of a field that a plan snapshots at compile time.
const FIELD_VALUE_ATTRS: [&str; 59] = [
    "many",
    "allow_nan",
    "tuple_fields",
    "precision",
    "inner",
    "format",
    "field_name",
    "field",
    "constant",
    "by_value",
    "DESERIALIZATION_CLASS",
    "DEFAULT_FORMAT",
    "AWARENESS",
    "data_key",
    "value_field",
    "validators",
    "validate_length",
    "unknown",
    "truthy",
    "timezone",
    "strict",
    "serialize_func",
    "rounding",
    "required",
    "pre_load",
    "post_load",
    "places",
    "num_type",
    "mapping_type",
    "load_default",
    "key_field",
    "falsy",
    "exploded",
    "error_messages",
    "enum",
    "dump_default",
    "deserialize_func",
    "default_timezone",
    "choices_text",
    "attribute",
    "as_string",
    "allow_none",
    "_unit_to_microseconds_mapping",
    "_serialize_method",
    "_deserialize_method",
    "_CHECK_ATTRIBUTE",
    "SERIALIZATION_FUNCS",
    "OBJ_TYPE",
    "DESERIALIZATION_FUNCS",
    "nested",
    "only",
    "exclude",
    "dump_only",
    "load_only",
    "parent",
    "root",
    "name",
    "default_error_messages",
    "_schema",
];

/// Attributes of a schema that a plan snapshots at compile time.
const SCHEMA_VALUE_ATTRS: [&str; 12] = [
    "opts",
    "load_fields",
    "fields",
    "error_messages",
    "dump_fields",
    "dict_class",
    "declared_fields",
    "_hooks",
    "many",
    "unknown",
    "partial",
    "set_class",
];

/// True if instances of the class (MRO dicts `dicts`, `object` excluded) may produce attribute
/// values that change without any dict mutation, which dict watchers cannot see:
/// * `__getattribute__` / `__getattr__` overridden anywhere in the MRO, or
/// * one of `names` resolves (first MRO dict that has it) to a descriptor — any object whose
///   type defines `__get__` (property, cached_property, custom descriptors, functions).
fn class_is_dynamic(
    py: Python<'_>,
    dicts: &[Bound<'_, PyDict>],
    names: &[&'static str],
) -> PyResult<bool> {
    for d in dicts {
        if d.contains(intern!(py, "__getattribute__"))? || d.contains(intern!(py, "__getattr__"))? {
            return Ok(true);
        }
    }
    for n in names {
        let key = istr(py, n);
        for d in dicts {
            if let Some(raw) = d.get_item(&key)? {
                if lookup_attr(raw.get_type().as_any(), intern!(py, "__get__"))?.is_some() {
                    return Ok(true);
                }
                break;
            }
        }
    }
    Ok(false)
}

fn class_info(
    py: Python<'_>,
    ty: &Bound<'_, PyAny>,
    names: &[&'static str],
    which: u8,
) -> PyResult<Arc<ClassInfo>> {
    let key = ty.as_ptr() as usize;
    let gen = watch::SHARED_GEN.load(Ordering::Relaxed);
    {
        let mut guard = CACHES.lock().unwrap_or_else(|e| e.into_inner());
        let c = guard.get_or_insert_with(|| Caches {
            gen,
            field: AddrMap::default(),
            schema: AddrMap::default(),
            validator: AddrMap::default(),
        });
        if c.gen != gen {
            // drop outside the lock is not required: ClassInfo drop only decrefs (no dict events
            // on heap types that are still referenced elsewhere); but be safe and move out.
            let old_f = std::mem::take(&mut c.field);
            let old_s = std::mem::take(&mut c.schema);
            let old_v = std::mem::take(&mut c.validator);
            c.gen = gen;
            drop(guard);
            drop((old_f, old_s, old_v));
        } else {
            let m = match which {
                0 => &c.field,
                1 => &c.schema,
                _ => &c.validator,
            };
            if let Some(ci) = m.get(&key) {
                if ci.is_for(py, ty) {
                    return Ok(ci.clone());
                }
            }
        }
    }
    // Build: watch every class dict along the MRO (monkeypatching invalidates all plans).
    let mro = ty.getattr(intern!(py, "__mro__"))?;
    let object_ty = py.get_type::<pyo3::types::PyAny>().into_any();
    let mut dicts = Vec::new();
    for base in mro.try_iter()? {
        let base = base?;
        if let Some(d) = watch::type_dict(&base) {
            watch::watch_shared(&d);
            if !base.is(&object_ty) {
                if let Ok(d) = d.cast_into::<PyDict>() {
                    dicts.push(d);
                }
            }
        }
    }
    let value_names: &[&str] = match which {
        0 => &FIELD_VALUE_ATTRS,
        1 => &SCHEMA_VALUE_ATTRS,
        _ => &[],
    };
    let dynamic = !value_names.is_empty() && class_is_dynamic(py, &dicts, value_names)?;
    let mut attrs = Vec::with_capacity(names.len());
    for n in names {
        attrs.push(
            lookup_attr(ty, &istr(py, n))?
                .map(|b| b.as_ptr() as usize)
                .unwrap_or(0),
        );
    }
    let ci = Arc::new(ClassInfo {
        ty: PyWeakrefReference::new(ty)?.unbind(),
        attrs,
        dynamic,
    });
    let mut guard = CACHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.as_mut() {
        if c.gen == gen {
            let m = match which {
                0 => &mut c.field,
                1 => &mut c.schema,
                _ => &mut c.validator,
            };
            if m.len() > 4096 {
                // Mostly entries of dead classes (cold-start patterns): drop them all; the
                // weakref objects are released after the lock.
                let old = std::mem::take(m);
                m.insert(key, ci.clone());
                drop(guard);
                drop(old);
                return Ok(ci);
            }
            let old = m.insert(key, ci.clone());
            drop(guard);
            drop(old);
        }
    }
    Ok(ci)
}

/// Addresses of `type(v).__call__` / `type(v)._format_error` (0 = absent), for identity
/// comparison against the engine's builtins only (see `ClassInfo`).
pub fn validator_class_attrs(py: Python<'_>, ty: &Bound<'_, PyAny>) -> PyResult<(usize, usize)> {
    let ci = class_info(py, ty, &["__call__", "_format_error"], 2)?;
    Ok((ci.attrs[0], ci.attrs[1]))
}

/// The resolved attribute of an instance: class attribute (if not shadowed by the instance
/// `__dict__`) compared by identity against a built-in function object.
struct Resolver<'a, 'py> {
    py: Python<'py>,
    obj: &'a Bound<'py, PyAny>,
    inst_dict: Option<Bound<'py, PyDict>>,
    ci: Arc<ClassInfo>,
    names: &'static [&'static str],
}

impl<'a, 'py> Resolver<'a, 'py> {
    fn shadowed(&self, i: usize) -> PyResult<bool> {
        match &self.inst_dict {
            Some(d) => Ok(d.get_item(intern_name(self.py, self.names[i]))?.is_some()),
            None => Ok(false),
        }
    }
    /// True iff attribute `i` is exactly `builtin`.
    fn is(&self, i: usize, builtin: &Obj) -> PyResult<bool> {
        if self.ci.attrs[i] == builtin.as_ptr() as usize {
            Ok(!self.shadowed(i)?)
        } else {
            Ok(false)
        }
    }
    /// For data descriptors (properties): instance dict cannot shadow.
    fn is_prop(&self, i: usize, builtin: &Obj) -> bool {
        self.ci.attrs[i] == builtin.as_ptr() as usize
    }
    fn bound(&self, i: usize) -> PyResult<Obj> {
        Ok(self
            .obj
            .getattr(intern_name(self.py, self.names[i]))?
            .unbind())
    }
}

fn intern_name<'py>(py: Python<'py>, n: &'static str) -> Bound<'py, PyString> {
    istr(py, n)
}

fn instance_dict<'py>(obj: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyDict>>> {
    let py = obj.py();
    match generic_getattr_opt(obj, intern!(py, "__dict__"))? {
        Some(d) if is_dict(&d) => Ok(Some(d.cast_into::<PyDict>().map_err(PyErr::from)?)),
        _ => Ok(None),
    }
}

// ===================================================================== compile

pub struct Compiler<'py> {
    pub py: Python<'py>,
    pub g: &'static G,
    pub flag: Arc<PlanFlag>,
    pub cache: AddrMap<Arc<FieldPlan>>,
    /// bound schema.get_attribute + whether it is overridden
    pub accessor: Obj,
    pub get_attribute_overridden: bool,
}

pub fn get_attr<'py>(o: &Bound<'py, PyAny>, name: &'static str) -> PyResult<Bound<'py, PyAny>> {
    o.getattr(istr(o.py(), name))
}

fn split_key(py: Python<'_>, key: &Bound<'_, PyAny>) -> PyResult<KeyPath> {
    if is_exact_str(key) {
        let s: String = key.extract()?;
        if s.contains('.') {
            let parts = s
                .split('.')
                .map(|p| PyString::new(py, p).into_any().unbind())
                .collect();
            return Ok(KeyPath::Dotted(parts));
        }
        return Ok(KeyPath::Single(key.clone().unbind()));
    }
    Ok(KeyPath::Generic(key.clone().unbind()))
}

impl<'py> Compiler<'py> {
    pub fn field(&mut self, field: &Bound<'py, PyAny>) -> PyResult<Arc<FieldPlan>> {
        let key = field.as_ptr() as usize;
        if let Some(fp) = self.cache.get(&key) {
            return Ok(fp.clone());
        }
        let fp = Arc::new(self.compile_field(field)?);
        self.cache.insert(key, fp.clone());
        Ok(fp)
    }

    fn compile_field(&mut self, field: &Bound<'py, PyAny>) -> PyResult<FieldPlan> {
        let py = self.py;
        let g = self.g;
        let ty = field.get_type().into_any();
        let ci = class_info(py, &ty, &FIELD_METHODS, 0)?;
        if ci.dynamic {
            DYNAMIC_FIELD.with(|d| d.set(true));
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "dynamic field attributes",
            ));
        }
        let inst_dict = instance_dict(field)?;
        if let Some(d) = &inst_dict {
            watch::watch_instance(d.as_any(), &self.flag, watch::Filter::Field);
        }
        let r = Resolver {
            py,
            obj: field,
            inst_dict,
            ci,
            names: &FIELD_METHODS,
        };

        let error_messages = gat!(field, "error_messages")?.unbind();
        let make_error = if r.is(M_MAKE_ERROR, &g.f_make_error)? {
            None
        } else {
            Some(r.bound(M_MAKE_ERROR)?)
        };

        // ---------------- serialize (outer)
        let ser = if r.is(M_SERIALIZE, &g.f_serialize)? {
            let check_attribute = gat!(field, "_CHECK_ATTRIBUTE")?.is_truthy()?;
            let get_value = if r.is(M_GET_VALUE, &g.f_get_value)? {
                None
            } else {
                Some(r.bound(M_GET_VALUE)?)
            };
            let dd = gat!(field, "dump_default")?;
            let default_callable = dd.is_callable();
            Ser::Native {
                check_attribute,
                get_value,
                dump_default: dd.unbind(),
                default_callable,
            }
        } else {
            Ser::Py(r.bound(M_SERIALIZE)?)
        };

        let ser_kind = self.ser_kind(field, &r)?;

        // ---------------- deserialize (outer)
        let de = if r.is(M_DESERIALIZE, &g.f_deserialize)? {
            let validate_missing = if r.is(M_VALIDATE_MISSING, &g.f_validate_missing)? {
                ValidateMissing::Std
            } else if r.is(M_VALIDATE_MISSING, &g.constant_validate_missing)? {
                ValidateMissing::NullOnly
            } else {
                ValidateMissing::Py(r.bound(M_VALIDATE_MISSING)?)
            };
            let required = gat!(field, "required")?.is_truthy()?;
            let allow_none = gat!(field, "allow_none")?.is_truthy()?;
            let ld = gat!(field, "load_default")?;
            let load_default_callable = ld.is_callable();
            let pre_load = gat!(field, "pre_load")?.unbind();
            let post_load = gat!(field, "post_load")?.unbind();
            let compiled = if r.is(M_VALIDATE, &g.f_validate)?
                && r.is_prop(M_VALIDATE_ALL, &g.f_validate_all)
            {
                let validators = gat!(field, "validators")?;
                self.validation(&validators)?
            } else {
                None
            };
            let validation = match compiled {
                Some(v) => v,
                None => Validation::Py(r.bound(M_VALIDATE)?),
            };
            De::Native {
                validate_missing,
                required,
                allow_none,
                load_default: ld.unbind(),
                load_default_callable,
                pre_load,
                post_load,
                validation,
            }
        } else {
            De::Py(r.bound(M_DESERIALIZE)?)
        };

        let de_kind = self.de_kind(field, &r)?;

        Ok(FieldPlan {
            field: field.clone().unbind(),
            ser,
            ser_kind,
            de,
            de_kind,
            make_error,
            error_messages,
        })
    }

    /// Compile `self.validators` for the base `Field._validate` (`And(*self.validators)`).
    /// None => run the bound Python `_validate` instead.
    pub fn validation(&mut self, validators: &Bound<'py, PyAny>) -> PyResult<Option<Validation>> {
        let py = self.py;
        let and_cls = self.g.v_and.bind(py);
        let (call, _) = validator_class_attrs(py, and_cls)?;
        if call != self.g.v_and_call.as_ptr() as usize {
            return Ok(None);
        }
        if !is_exact_list(validators) {
            return Ok(None);
        }
        let list = validators.cast::<PyList>().map_err(PyErr::from)?;
        if list.is_empty() {
            return Ok(Some(Validation::Native {
                list: validators.clone().unbind(),
                compiled: vec![],
            }));
        }
        let mut compiled = Vec::with_capacity(list.len());
        for v in list.iter() {
            let p = compile_validator(py, self.g, &v)?;
            compiled.push((v.unbind(), p));
        }
        Ok(Some(Validation::Native {
            list: validators.clone().unbind(),
            compiled,
        }))
    }

    fn num_format(
        &mut self,
        field: &Bound<'py, PyAny>,
        r: &Resolver<'_, 'py>,
    ) -> PyResult<NumFormat> {
        let py = self.py;
        let g = self.g;
        if r.is(M_FORMAT_NUM, &g.number_format_num)? {
            let nt = gat!(field, "num_type")?;
            if nt.is(py.get_type::<pyo3::types::PyInt>()) {
                Ok(NumFormat::Int)
            } else if nt.is(py.get_type::<pyo3::types::PyFloat>()) {
                Ok(NumFormat::Float)
            } else {
                Ok(NumFormat::Call(nt.unbind()))
            }
        } else if r.is(M_FORMAT_NUM, &g.decimal_format_num)? {
            let places = gat!(field, "places")?;
            let places = if places.is_none() {
                None
            } else {
                Some(places.unbind())
            };
            Ok(NumFormat::Decimal {
                places,
                rounding: gat!(field, "rounding")?.unbind(),
                allow_nan: gat!(field, "allow_nan")?.is_truthy()?,
            })
        } else {
            Ok(NumFormat::Py(r.bound(M_FORMAT_NUM)?))
        }
    }

    fn nested(&mut self, field: &Bound<'py, PyAny>) -> PyResult<NestedP> {
        // `Nested.schema` is evaluated on every use (never cached in the plan), so the lazy
        // `_schema` assignment does not invalidate plans (see `watch::Filter::Field`).
        Ok(NestedP {
            field: field.clone().unbind(),
            resolved: None,
            many: gat!(field, "many")?.unbind(),
            unknown: gat!(field, "unknown")?.unbind(),
        })
    }

    fn ser_kind(&mut self, field: &Bound<'py, PyAny>, r: &Resolver<'_, 'py>) -> PyResult<SerKind> {
        let py = self.py;
        let g = self.g;
        let sp = match r.ci.attrs[M__SERIALIZE] {
            a if a != 0 && !r.shadowed(M__SERIALIZE)? => a as *mut pyo3::ffi::PyObject,
            _ => return Ok(SerKind::Py(r.bound(M__SERIALIZE)?)),
        };
        let k = if sp == g.f_base_serialize.as_ptr() {
            SerKind::Raw
        } else if sp == g.string_ser.as_ptr() {
            if self.utils_fn_ok("ensure_text_type", &g.utils_ensure_text_type)? {
                SerKind::String
            } else {
                SerKind::Py(r.bound(M__SERIALIZE)?)
            }
        } else if sp == g.uuid_ser.as_ptr() {
            SerKind::Uuid
        } else if sp == g.number_ser.as_ptr() {
            let format = self.num_format(field, r)?;
            let to_string = if r.is(M_TO_STRING, &g.number_to_string)? {
                ToStr::Str
            } else if r.is(M_TO_STRING, &g.decimal_to_string)? {
                ToStr::DecimalF
            } else {
                ToStr::Py(r.bound(M_TO_STRING)?)
            };
            SerKind::Number {
                format,
                to_string,
                as_string: gat!(field, "as_string")?.is_truthy()?,
            }
        } else if sp == g.temporal_ser.as_ptr() {
            let fmt = gat!(field, "format")?;
            let fmt = if fmt.is_truthy()? {
                fmt
            } else {
                gat!(field, "DEFAULT_FORMAT")?
            };
            let funcs = gat!(field, "SERIALIZATION_FUNCS")?;
            if is_dict(&funcs) {
                watch::watch_shared(&funcs);
            }
            let func = funcs.call_method1(intern!(py, "get"), (&fmt,))?;
            let f = if !func.is_truthy()? {
                TempSerFn::Strftime(fmt.unbind())
            } else if func.is(g.sf_dt_iso.bind(py)) {
                TempSerFn::Iso(0)
            } else if func.is(g.sf_time_iso.bind(py)) {
                TempSerFn::Iso(1)
            } else if func.is(g.sf_date_iso.bind(py)) {
                TempSerFn::Iso(2)
            } else if func.is(g.sf_rfc.bind(py)) {
                TempSerFn::Rfc
            } else if func.is(g.sf_timestamp.bind(py)) {
                TempSerFn::Timestamp
            } else if func.is(g.sf_timestamp_ms.bind(py)) {
                TempSerFn::TimestampMs
            } else {
                TempSerFn::Call(func.unbind())
            };
            SerKind::Temporal { f }
        } else if sp == g.timedelta_ser.as_ptr() {
            if !self.utils_fn_ok("timedelta_to_microseconds", &g.utils_timedelta_to_us)? {
                return Ok(SerKind::Py(r.bound(M__SERIALIZE)?));
            }
            let mapping = gat!(field, "_unit_to_microseconds_mapping")?;
            if is_dict(&mapping) {
                watch::watch_shared(&mapping);
            }
            let unit = mapping.get_item(gat!(field, "precision")?)?;
            let unit_i = if is_exact_int(&unit) {
                unit.extract::<i64>().ok().filter(|u| *u > 0)
            } else {
                None
            };
            SerKind::TimeDelta {
                unit: unit.unbind(),
                unit_i,
            }
        } else if sp == g.mapping_ser.as_ptr() {
            let (mapping_type, key, value, any_field) = self.mapping_parts(field)?;
            SerKind::Mapping {
                mapping_type,
                key,
                value,
                any_field,
            }
        } else if sp == g.list_ser.as_ptr() {
            let inner = gat!(field, "inner")?;
            SerKind::List(self.field(&inner)?)
        } else if sp == g.tuple_ser.as_ptr() {
            let list = gat!(field, "tuple_fields")?;
            let mut fields = Vec::new();
            for f in list.try_iter()? {
                fields.push(self.field(&f?)?);
            }
            SerKind::Tuple {
                fields,
                list: list.unbind(),
            }
        } else if sp == g.nested_ser.as_ptr() {
            if !r.is_prop(M_SCHEMA, &g.nested_schema_prop) {
                return Ok(SerKind::Py(r.bound(M__SERIALIZE)?));
            }
            SerKind::Nested(self.nested(field)?)
        } else if sp == g.pluck_ser.as_ptr() {
            if !r.is_prop(M_SCHEMA, &g.nested_schema_prop) || !r.is_prop(M_FDK, &g.pluck_fdk_prop) {
                return Ok(SerKind::Py(r.bound(M__SERIALIZE)?));
            }
            SerKind::Pluck {
                nested: self.nested(field)?,
                field_name: gat!(field, "field_name")?.unbind(),
                many: gat!(field, "many")?.is_truthy()?,
            }
        } else if sp == g.ip_ser.as_ptr() || sp == g.ipi_ser.as_ptr() {
            SerKind::Ip {
                exploded: gat!(field, "exploded")?.is_truthy()?,
            }
        } else if sp == g.enum_ser.as_ptr() {
            let inner = gat!(field, "field")?;
            SerKind::Enum {
                by_value: gat!(field, "by_value")?.is_truthy()?,
                inner: self.field(&inner)?,
            }
        } else if sp == g.method_ser.as_ptr() {
            let m = gat!(field, "_serialize_method")?;
            SerKind::Method(if m.is_none() { None } else { Some(m.unbind()) })
        } else if sp == g.function_ser.as_ptr() {
            SerKind::Function(gat!(field, "serialize_func")?.unbind())
        } else if sp == g.constant_ser.as_ptr() {
            SerKind::Constant(gat!(field, "constant")?.unbind())
        } else {
            SerKind::Py(r.bound(M__SERIALIZE)?)
        };
        Ok(k)
    }

    fn utils_fn_ok(&self, name: &'static str, captured: &Obj) -> PyResult<bool> {
        let py = self.py;
        let utils = py.import(intern!(py, "marshmallow.utils"))?;
        Ok(get_attr(utils.as_any(), name)?.is(captured.bind(py)))
    }

    #[allow(clippy::type_complexity)]
    fn mapping_parts(
        &mut self,
        field: &Bound<'py, PyAny>,
    ) -> PyResult<(
        Option<Obj>,
        Option<Arc<FieldPlan>>,
        Option<Arc<FieldPlan>>,
        bool,
    )> {
        let py = self.py;
        let mt = gat!(field, "mapping_type")?;
        let mapping_type = if mt.is(py.get_type::<PyDict>()) {
            None
        } else {
            Some(mt.unbind())
        };
        let kf = gat!(field, "key_field")?;
        let vf = gat!(field, "value_field")?;
        let any_field = vf.is_truthy()? || kf.is_truthy()?;
        let key = if kf.is_none() {
            None
        } else {
            Some(self.field(&kf)?)
        };
        let value = if vf.is_none() {
            None
        } else {
            Some(self.field(&vf)?)
        };
        Ok((mapping_type, key, value, any_field))
    }

    fn de_kind(&mut self, field: &Bound<'py, PyAny>, r: &Resolver<'_, 'py>) -> PyResult<DeKind> {
        let py = self.py;
        let g = self.g;
        let sp = match r.ci.attrs[M__DESERIALIZE] {
            a if a != 0 && !r.shadowed(M__DESERIALIZE)? => a as *mut pyo3::ffi::PyObject,
            _ => return Ok(DeKind::Py(r.bound(M__DESERIALIZE)?)),
        };
        let k = if sp == g.f_base_deserialize.as_ptr() {
            DeKind::Raw
        } else if sp == g.string_de.as_ptr() {
            if self.utils_fn_ok("ensure_text_type", &g.utils_ensure_text_type)? {
                DeKind::String
            } else {
                DeKind::Py(r.bound(M__DESERIALIZE)?)
            }
        } else if sp == g.uuid_de.as_ptr() {
            let validated = if r.is(M_VALIDATED, &g.uuid_validated)? {
                None
            } else {
                Some(r.bound(M_VALIDATED)?)
            };
            DeKind::Uuid { validated }
        } else if sp == g.number_de.as_ptr() {
            let validated = if r.is(M_VALIDATED, &g.number_validated)? {
                NumValidated::Number
            } else if r.is(M_VALIDATED, &g.integer_validated)? {
                NumValidated::Integer {
                    strict: gat!(field, "strict")?.is_truthy()?,
                }
            } else if r.is(M_VALIDATED, &g.float_validated)? {
                let an = gat!(field, "allow_nan")?;
                NumValidated::Float {
                    allow_nan_is_false: an.is(pyo3::types::PyBool::new(py, false).as_any()),
                }
            } else if r.is(M_VALIDATED, &g.decimal_validated)? {
                NumValidated::Decimal {
                    allow_nan: gat!(field, "allow_nan")?.is_truthy()?,
                }
            } else {
                NumValidated::Py(r.bound(M_VALIDATED)?)
            };
            let format = self.num_format(field, r)?;
            DeKind::Number { validated, format }
        } else if sp == g.boolean_de.as_ptr() {
            DeKind::Boolean {
                truthy: gat!(field, "truthy")?.unbind(),
                falsy: gat!(field, "falsy")?.unbind(),
            }
        } else if sp == g.temporal_de.as_ptr()
            || sp == g.naive_de.as_ptr()
            || sp == g.aware_de.as_ptr()
        {
            let obj_type_name = gat!(field, "OBJ_TYPE")?;
            let dtmod = py.import("datetime")?;
            let obj_type = dtmod.getattr(obj_type_name.cast::<PyString>().map_err(PyErr::from)?)?;
            let fmt = gat!(field, "format")?;
            let fmt = if fmt.is_truthy()? {
                fmt
            } else {
                gat!(field, "DEFAULT_FORMAT")?
            };
            let funcs = gat!(field, "DESERIALIZATION_FUNCS")?;
            if is_dict(&funcs) {
                watch::watch_shared(&funcs);
            }
            let func = funcs.call_method1(intern!(py, "get"), (&fmt,))?;
            let f = if func.is_truthy()? {
                if func.is(g.df_dt_iso.bind(py)) {
                    TempDeFn::Iso(0)
                } else if func.is(g.df_time_iso.bind(py)) {
                    TempDeFn::Iso(1)
                } else if func.is(g.df_date_iso.bind(py)) {
                    TempDeFn::Iso(2)
                } else if func.is(g.df_rfc.bind(py)) {
                    TempDeFn::Rfc
                } else if func.is(g.df_timestamp.bind(py)) {
                    TempDeFn::Timestamp
                } else if func.is(g.df_timestamp_ms.bind(py)) {
                    TempDeFn::TimestampMs
                } else {
                    TempDeFn::Call(func.unbind())
                }
            } else if r.is(M_MAKE_OBJ, &g.dt_make)? {
                TempDeFn::Strptime {
                    fmt: fmt.unbind(),
                    which: 0,
                }
            } else if r.is(M_MAKE_OBJ, &g.time_make)? {
                TempDeFn::Strptime {
                    fmt: fmt.unbind(),
                    which: 1,
                }
            } else if r.is(M_MAKE_OBJ, &g.date_make)? {
                TempDeFn::Strptime {
                    fmt: fmt.unbind(),
                    which: 2,
                }
            } else {
                TempDeFn::MakePy {
                    func: r.bound(M_MAKE_OBJ)?,
                    fmt: fmt.unbind(),
                }
            };
            let awareness = if sp == g.naive_de.as_ptr() {
                Awareness::Naive {
                    timezone: gat!(field, "timezone")?.unbind(),
                    awareness: gat!(field, "AWARENESS")?.unbind(),
                }
            } else if sp == g.aware_de.as_ptr() {
                Awareness::Aware {
                    default_tz: gat!(field, "default_timezone")?.unbind(),
                    awareness: gat!(field, "AWARENESS")?.unbind(),
                }
            } else {
                Awareness::None
            };
            DeKind::Temporal {
                obj_type: obj_type.unbind(),
                obj_type_name: obj_type_name.unbind(),
                f,
                awareness,
            }
        } else if sp == g.timedelta_de.as_ptr() {
            DeKind::TimeDelta {
                precision: gat!(field, "precision")?.unbind(),
            }
        } else if sp == g.mapping_de.as_ptr() {
            let (mapping_type, key, value, any_field) = self.mapping_parts(field)?;
            DeKind::Mapping {
                mapping_type,
                key,
                value,
                any_field,
            }
        } else if sp == g.list_de.as_ptr() {
            let inner = gat!(field, "inner")?;
            DeKind::List(self.field(&inner)?)
        } else if sp == g.tuple_de.as_ptr() {
            let list = gat!(field, "tuple_fields")?;
            let mut fields = Vec::new();
            for f in list.try_iter()? {
                fields.push(self.field(&f?)?);
            }
            let vl = gat!(field, "validate_length")?;
            let validate_length = Some(compile_validator(py, g, &vl)?);
            DeKind::Tuple {
                fields,
                list: list.unbind(),
                validate_length,
                validate_length_obj: vl.unbind(),
            }
        } else if sp == g.nested_de.as_ptr() {
            if !r.is_prop(M_SCHEMA, &g.nested_schema_prop)
                || !r.is(M_TEST_COLLECTION, &g.nested_test_collection)?
                || !r.is(M_LOAD, &g.nested_load)?
            {
                return Ok(DeKind::Py(r.bound(M__DESERIALIZE)?));
            }
            DeKind::Nested(self.nested(field)?)
        } else if sp == g.pluck_de.as_ptr() {
            if !r.is_prop(M_SCHEMA, &g.nested_schema_prop)
                || !r.is_prop(M_FDK, &g.pluck_fdk_prop)
                || !r.is(M_TEST_COLLECTION, &g.nested_test_collection)?
                || !r.is(M_LOAD, &g.nested_load)?
            {
                return Ok(DeKind::Py(r.bound(M__DESERIALIZE)?));
            }
            DeKind::Pluck {
                nested: self.nested(field)?,
                field_name: gat!(field, "field_name")?.unbind(),
                many: gat!(field, "many")?.is_truthy()?,
            }
        } else if sp == g.ip_de.as_ptr() {
            if !self.utils_fn_ok("ensure_text_type", &g.utils_ensure_text_type)? {
                return Ok(DeKind::Py(r.bound(M__DESERIALIZE)?));
            }
            let c = gat!(field, "DESERIALIZATION_CLASS")?;
            let c = if c.is_truthy()? {
                c
            } else {
                py.import("ipaddress")?.getattr("ip_address")?
            };
            let cls = if c.is(g.ipv4addr.bind(py)) {
                IpCls::V4
            } else if c.is(g.ipv6addr.bind(py)) {
                IpCls::V6
            } else if c.is(g.ip_address.bind(py)) {
                IpCls::Any
            } else {
                IpCls::Call(c.unbind())
            };
            DeKind::Ip(cls)
        } else if sp == g.ipi_de.as_ptr() {
            if !self.utils_fn_ok("ensure_text_type", &g.utils_ensure_text_type)? {
                return Ok(DeKind::Py(r.bound(M__DESERIALIZE)?));
            }
            let c = gat!(field, "DESERIALIZATION_CLASS")?;
            let c = if c.is_truthy()? {
                c
            } else {
                py.import("ipaddress")?.getattr("ip_interface")?
            };
            DeKind::IpIface(c.unbind())
        } else if sp == g.enum_de.as_ptr() {
            let inner = gat!(field, "field")?;
            DeKind::Enum {
                enum_cls: gat!(field, "enum")?.unbind(),
                by_value: gat!(field, "by_value")?.is_truthy()?,
                inner: self.field(&inner)?,
                choices_text: gat!(field, "choices_text")?.unbind(),
            }
        } else if sp == g.method_de.as_ptr() {
            let m = gat!(field, "_deserialize_method")?;
            DeKind::Method(if m.is_none() { None } else { Some(m.unbind()) })
        } else if sp == g.function_de.as_ptr() {
            let f = gat!(field, "deserialize_func")?;
            let truthy = f.is_truthy()?;
            DeKind::Function {
                func: f.unbind(),
                truthy,
            }
        } else if sp == g.constant_de.as_ptr() {
            DeKind::Constant(gat!(field, "constant")?.unbind())
        } else {
            DeKind::Py(r.bound(M__DESERIALIZE)?)
        };
        Ok(k)
    }
}

thread_local! {
    /// Set by `compile_field` when it meets a field whose class is dynamic (it then aborts the
    /// compilation with an error that `compile_schema` turns into a Python-only plan).
    static DYNAMIC_FIELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A plan that only says "run the original Python methods" (`dump_ok`/`do_load_ok` false).
fn python_only_plan(
    py: Python<'_>,
    schema: &Bound<'_, PyAny>,
    flag: Arc<PlanFlag>,
    shared_gen: u64,
    reason: &str,
) -> SchemaPlan {
    SchemaPlan {
        owner: schema.clone().unbind(),
        flag,
        shared_gen,
        dump_ok: false,
        dump_entry_ok: false,
        do_load_ok: false,
        load_entry_ok: false,
        validate_ok: false,
        dict_class: None,
        accessor: py.None(),
        get_attribute_overridden: false,
        handle_error: None,
        index_errors: false,
        error_messages: py.None(),
        hooks: [None, None, None, None, None, None],
        hooks_obj: py.None(),
        dump_fields: Vec::new(),
        load_fields: Vec::new(),
        load_keys: None,
        fields: py.None(),
        declared_fields: py.None(),
        dump_fields_obj: py.None(),
        load_fields_obj: py.None(),
        reason: reason.to_string(),
    }
}

/// Compile a plan for `schema` (never raises for "unsupported" shapes: those simply disable
/// the corresponding native capability so the Python orchestration runs instead).
pub fn compile_schema<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
) -> PyResult<SchemaPlan> {
    let flag = PlanFlag::new();
    let shared_gen = watch::SHARED_GEN.load(Ordering::Relaxed);
    DYNAMIC_FIELD.with(|d| d.set(false));
    match compile_schema_inner(py, g, schema, flag.clone(), shared_gen) {
        Err(_) if DYNAMIC_FIELD.with(|d| d.replace(false)) => {
            // No attribute of the dynamic field (nor of any field after it) has been read.
            Ok(python_only_plan(
                py,
                schema,
                flag,
                shared_gen,
                "dynamic field attributes",
            ))
        }
        r => r,
    }
}

fn compile_schema_inner<'py>(
    py: Python<'py>,
    g: &'static G,
    schema: &Bound<'py, PyAny>,
    flag: Arc<PlanFlag>,
    shared_gen: u64,
) -> PyResult<SchemaPlan> {
    let ty = schema.get_type().into_any();
    let ci = class_info(py, &ty, &SCHEMA_METHODS, 1)?;
    if ci.dynamic {
        // `__getattribute__`/`__getattr__` or descriptors for attributes a plan would snapshot:
        // run the original Python code, without reading any schema attribute here.
        return Ok(python_only_plan(
            py,
            schema,
            flag,
            shared_gen,
            "dynamic schema attributes",
        ));
    }
    let inst_dict = instance_dict(schema)?;
    if let Some(d) = &inst_dict {
        watch::watch_instance(d.as_any(), &flag, watch::Filter::Schema);
    }
    let r = Resolver {
        py,
        obj: schema,
        inst_dict,
        ci,
        names: &SCHEMA_METHODS,
    };
    let mut reason = String::new();
    let mut base = |i: usize, b: &Obj| -> PyResult<bool> {
        let ok = r.is(i, b)?;
        if !ok {
            if !reason.is_empty() {
                reason.push_str(", ");
            }
            reason.push_str(SCHEMA_METHODS[i]);
        }
        Ok(ok)
    };
    let dump_base = base(0, &g.s_dump)?;
    let load_base = base(1, &g.s_load)?;
    let do_load_base = base(2, &g.s_do_load)?;
    let ser_base = base(3, &g.s_serialize)?;
    let deser_base = base(4, &g.s_deserialize)?;
    let inv_dump = base(5, &g.s_invoke_dump)?;
    let inv_load = base(6, &g.s_invoke_load)?;
    let inv_fv = base(7, &g.s_invoke_field_validators)?;
    let inv_sv = base(8, &g.s_invoke_schema_validators)?;
    let inv_p = base(9, &g.s_invoke_processors)?;
    let run_v = base(10, &g.s_run_validator)?;
    let cas = base(11, &g.s_call_and_store)?;
    let get_attribute_overridden = !r.is(12, &g.s_get_attribute)?;
    let handle_error_base = r.is(13, &g.s_handle_error)?;

    let mut dump_ok = ser_base && inv_dump && inv_p;
    let mut do_load_ok = deser_base && inv_load && inv_fv && inv_sv && inv_p && run_v && cas;

    let accessor = gat!(schema, "get_attribute")?.unbind();
    let handle_error = if handle_error_base {
        None
    } else {
        Some(gat!(schema, "handle_error")?.unbind())
    };

    let dict_class_obj = gat!(schema, "dict_class")?;
    let dict_class = if dict_class_obj.is(py.get_type::<PyDict>()) {
        None
    } else {
        Some(dict_class_obj.unbind())
    };

    let opts = gat!(schema, "opts")?;
    if let Some(d) = instance_dict(&opts)? {
        watch::watch_shared(d.as_any());
    }
    let index_errors = gat!(&opts, "index_errors")?.is_truthy()?;
    let error_messages = gat!(schema, "error_messages")?.unbind();

    let hooks_obj = gat!(schema, "_hooks")?;
    // Read without inserting: `_hooks` is a defaultdict and the reference subscripts each tag
    // lazily (dict key order is observable), so a missing tag stays missing until run time.
    let mut hooks: Vec<Option<Obj>> = Vec::with_capacity(6);
    for t in HOOK_TAGS {
        let v = if is_dict(&hooks_obj) {
            hooks_obj
                .cast::<PyDict>()
                .map_err(PyErr::from)?
                .get_item(t)?
        } else {
            None
        };
        hooks.push(v.map(|b| b.unbind()));
    }
    if is_dict(&hooks_obj) {
        // Per-class dict: a mutation invalidates only the plans that read it; the lazy tag
        // insertion done by every first dump/load does not (see `watch::Filter::Hooks`).
        watch::watch_instance(&hooks_obj, &flag, watch::Filter::Hooks);
    }
    let hooks: [Option<Obj>; 6] = hooks
        .try_into()
        .map_err(|_| PyErr::new::<pyo3::exceptions::PyRuntimeError, _>("hooks"))?;

    let fields = gat!(schema, "fields")?;
    let declared_fields = gat!(schema, "declared_fields")?;
    let dump_fields_obj = gat!(schema, "dump_fields")?;
    let load_fields_obj = gat!(schema, "load_fields")?;
    for d in [
        &fields,
        &declared_fields,
        &dump_fields_obj,
        &load_fields_obj,
    ] {
        if is_dict(d) {
            watch::watch_instance(d, &flag, watch::Filter::All);
        }
    }

    let mut c = Compiler {
        py,
        g,
        flag: flag.clone(),
        cache: AddrMap::default(),
        accessor: accessor.clone_ref(py),
        get_attribute_overridden,
    };

    let mut dump_fields = Vec::new();
    if dump_ok {
        match items_of(&dump_fields_obj)? {
            Some(items) => {
                for (name, field) in items {
                    let fp = c.field(&field)?;
                    let data_key = gat!(&field, "data_key")?;
                    let out_key = if data_key.is_none() {
                        name.clone()
                    } else {
                        data_key
                    };
                    let getter = entry_getter(&c, &fp, &field, &name)?;
                    dump_fields.push(DumpEntry {
                        attr_name: name.unbind(),
                        out_key: out_key.unbind(),
                        fp,
                        getter,
                    });
                }
            }
            None => {
                dump_ok = false;
                reason.push_str(" dump_fields-not-dict");
            }
        }
    }

    let mut load_fields = Vec::new();
    let mut load_keys = None;
    if do_load_ok {
        match items_of(&load_fields_obj)? {
            Some(items) => {
                let keys = PySet::empty(py)?;
                for (name, field) in items {
                    let fp = c.field(&field)?;
                    let data_key = gat!(&field, "data_key")?;
                    let field_name = if data_key.is_none() {
                        name.clone()
                    } else {
                        data_key
                    };
                    keys.add(&field_name)?;
                    let attribute = gat!(&field, "attribute")?;
                    let tkey = if attribute.is_truthy()? {
                        attribute
                    } else {
                        name.clone()
                    };
                    let target = if is_exact_str(&tkey) {
                        let s: String = tkey.extract()?;
                        if s.contains('.') {
                            let parts = s
                                .split('.')
                                .map(|p| PyString::new(py, p).into_any().unbind())
                                .collect();
                            Target::Dotted(tkey.unbind(), parts)
                        } else {
                            Target::Key(tkey.unbind())
                        }
                    } else {
                        Target::Generic(tkey.unbind())
                    };
                    load_fields.push(LoadEntry {
                        attr_name: name.unbind(),
                        field_name: field_name.unbind(),
                        target,
                        fp,
                    });
                }
                load_keys = Some(keys.into_any().unbind());
            }
            None => {
                do_load_ok = false;
                reason.push_str(" load_fields-not-dict");
            }
        }
    }

    let dump_entry_ok = dump_ok && dump_base;
    let load_entry_ok = do_load_ok && do_load_base && load_base;
    let hooks_arr = hooks;
    Ok(SchemaPlan {
        owner: schema.clone().unbind(),
        flag,
        shared_gen,
        dump_ok,
        dump_entry_ok,
        do_load_ok,
        load_entry_ok,
        validate_ok: do_load_ok && do_load_base,
        dict_class,
        accessor,
        get_attribute_overridden,
        handle_error,
        index_errors,
        error_messages,
        hooks: hooks_arr,
        hooks_obj: hooks_obj.unbind(),
        dump_fields,
        load_fields,
        load_keys,
        fields: fields.unbind(),
        declared_fields: declared_fields.unbind(),
        dump_fields_obj: dump_fields_obj.unbind(),
        load_fields_obj: load_fields_obj.unbind(),
        reason,
    })
}

/// The value getter of a dump entry: `Field.get_value(obj, attr, accessor=schema.get_attribute)`
/// with `check_key = attr if field.attribute is None else field.attribute`.
fn entry_getter(
    c: &Compiler<'_>,
    fp: &Arc<FieldPlan>,
    field: &Bound<'_, PyAny>,
    name: &Bound<'_, PyAny>,
) -> PyResult<Getter> {
    let py = c.py;
    match &fp.ser {
        Ser::Native {
            get_value: Some(gv),
            ..
        } => Ok(Getter::PyGetValue {
            get_value: gv.clone_ref(py),
        }),
        Ser::Native {
            get_value: None, ..
        } => {
            let attribute = gat!(field, "attribute")?;
            let check_key = if attribute.is_none() {
                name.clone()
            } else {
                attribute
            };
            if c.get_attribute_overridden {
                Ok(Getter::Accessor {
                    accessor: c.accessor.clone_ref(py),
                    key: check_key.unbind(),
                })
            } else {
                Ok(Getter::Native(split_key(py, &check_key)?))
            }
        }
        Ser::Py(_) => Ok(Getter::Native(KeyPath::Generic(py.None()))),
    }
}

/// Iterate `obj.items()` (dicts only; other mappings disable the native path).
#[allow(clippy::type_complexity)]
fn items_of<'py>(
    obj: &Bound<'py, PyAny>,
) -> PyResult<Option<Vec<(Bound<'py, PyAny>, Bound<'py, PyAny>)>>> {
    if is_exact_dict(obj) {
        let d = obj.cast::<PyDict>().map_err(PyErr::from)?;
        return Ok(Some(d.iter().collect()));
    }
    if is_dict(obj) {
        let py = obj.py();
        let mut v = Vec::new();
        for item in obj.call_method0(intern!(py, "items"))?.try_iter()? {
            v.push(item?.extract()?);
        }
        return Ok(Some(v));
    }
    Ok(None)
}

fn ser_name(k: &SerKind) -> &'static str {
    match k {
        SerKind::Raw => "raw",
        SerKind::String => "string",
        SerKind::Uuid => "uuid",
        SerKind::Number { .. } => "number",
        SerKind::Temporal { .. } => "temporal",
        SerKind::TimeDelta { .. } => "timedelta",
        SerKind::Mapping { .. } => "mapping",
        SerKind::List(_) => "list",
        SerKind::Tuple { .. } => "tuple",
        SerKind::Nested(_) => "nested",
        SerKind::Pluck { .. } => "pluck",
        SerKind::Ip { .. } => "ip",
        SerKind::Enum { .. } => "enum",
        SerKind::Method(_) => "method",
        SerKind::Function(_) => "function",
        SerKind::Constant(_) => "constant",
        SerKind::Py(_) => "custom",
    }
}

fn de_name(k: &DeKind) -> &'static str {
    match k {
        DeKind::Raw => "raw",
        DeKind::String => "string",
        DeKind::Uuid { validated: None } => "uuid",
        DeKind::Uuid { .. } => "uuid(custom _validated)",
        DeKind::Number {
            validated: NumValidated::Py(_),
            ..
        } => "number(custom _validated)",
        DeKind::Number {
            format: NumFormat::Py(_),
            ..
        } => "number(custom _format_num)",
        DeKind::Number { .. } => "number",
        DeKind::Boolean { .. } => "boolean",
        DeKind::Temporal {
            f: TempDeFn::MakePy { .. },
            ..
        } => "temporal(custom _make_object_from_format)",
        DeKind::Temporal { .. } => "temporal",
        DeKind::TimeDelta { .. } => "timedelta",
        DeKind::Mapping { .. } => "mapping",
        DeKind::List(_) => "list",
        DeKind::Tuple { .. } => "tuple",
        DeKind::Nested(_) => "nested",
        DeKind::Pluck { .. } => "pluck",
        DeKind::Ip(_) => "ip",
        DeKind::IpIface(_) => "ip_interface",
        DeKind::Enum { .. } => "enum",
        DeKind::Method(_) => "method",
        DeKind::Function { .. } => "function",
        DeKind::Constant(_) => "constant",
        DeKind::Py(_) => "custom",
    }
}

fn field_desc<'py>(py: Python<'py>, fp: &FieldPlan) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item(
        "serialize",
        if matches!(fp.ser, Ser::Native { .. }) {
            "native"
        } else {
            "custom"
        },
    )?;
    d.set_item("_serialize", ser_name(&fp.ser_kind))?;
    let (de, val) = match &fp.de {
        De::Native { validation, .. } => (
            "native",
            match validation {
                Validation::None => "none".to_string(),
                Validation::Py(_) => "custom".to_string(),
                Validation::Native { compiled, .. } => {
                    let n = compiled
                        .iter()
                        .filter(|(_, p)| !matches!(p, VPlan::Py(_)))
                        .count();
                    format!("{}/{} native", n, compiled.len())
                }
            },
        ),
        De::Py(_) => ("custom", "n/a".to_string()),
    };
    d.set_item("deserialize", de)?;
    d.set_item("_deserialize", de_name(&fp.de_kind))?;
    d.set_item("validators", val)?;
    d.set_item(
        "make_error",
        if fp.make_error.is_some() {
            "custom"
        } else {
            "native"
        },
    )?;
    Ok(d)
}

/// `marshmallow._native.plan_info(schema)` payload.
pub fn describe<'py>(py: Python<'py>, p: &SchemaPlan) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("dump_native", p.dump_ok)?;
    d.set_item("load_native", p.do_load_ok)?;
    d.set_item("validate_native", p.validate_ok)?;
    d.set_item("nested_dump_native", p.dump_entry_ok)?;
    d.set_item("nested_load_native", p.load_entry_ok)?;
    d.set_item("python_orchestration", p.reason.trim())?;
    d.set_item("get_attribute_overridden", p.get_attribute_overridden)?;
    d.set_item("handle_error_overridden", p.handle_error.is_some())?;
    let df = PyDict::new(py);
    for e in &p.dump_fields {
        df.set_item(e.attr_name.bind(py), field_desc(py, &e.fp)?)?;
    }
    d.set_item("dump_fields", df)?;
    let lf = PyDict::new(py);
    for e in &p.load_fields {
        lf.set_item(e.attr_name.bind(py), field_desc(py, &e.fp)?)?;
    }
    d.set_item("load_fields", lf)?;
    Ok(d)
}
