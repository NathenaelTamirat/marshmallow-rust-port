//! Python objects captured once at `marshmallow` import time (`_native._init`): the built-in
//! function objects used for method-identity eligibility checks, sentinels, exception classes
//! and stdlib types/functions.

use crate::pyutil::Obj;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyString, PyTuple};

/// Objects captured from the marshmallow modules and the stdlib at import time. Some are
/// kept only for identity checks performed through `leaf::init_std` or for diagnostics.
#[allow(dead_code)]
pub struct G {
    pub missing: Obj,
    pub validation_error: Obj,
    pub schema_key: Obj, // "_schema"
    pub raise_: Obj,     // "raise"
    pub include: Obj,    // "include"
    pub exclude: Obj,    // "exclude"
    pub fallback: Obj,   // sentinel returned to Python when the native path does not apply

    // abc
    pub abc_mapping: Obj,
    pub abc_sequence: Obj,
    pub numbers_integral: Obj,

    // Schema methods
    pub s_dump: Obj,
    pub s_load: Obj,
    pub s_do_load: Obj,
    pub s_serialize: Obj,
    pub s_deserialize: Obj,
    pub s_invoke_dump: Obj,
    pub s_invoke_load: Obj,
    pub s_invoke_field_validators: Obj,
    pub s_invoke_schema_validators: Obj,
    pub s_invoke_processors: Obj,
    pub s_run_validator: Obj,
    pub s_call_and_store: Obj,
    pub s_get_attribute: Obj,
    pub s_handle_error: Obj,

    // Field base
    pub f_serialize: Obj,
    pub f_deserialize: Obj,
    pub f_get_value: Obj,
    pub f_validate_missing: Obj,
    pub f_make_error: Obj,
    pub f_validate: Obj,
    pub f_validate_all: Obj, // property
    pub f_base_serialize: Obj,
    pub f_base_deserialize: Obj,

    pub string_ser: Obj,
    pub string_de: Obj,
    pub uuid_ser: Obj,
    pub uuid_de: Obj,
    pub uuid_validated: Obj,
    pub number_ser: Obj,
    pub number_de: Obj,
    pub number_validated: Obj,
    pub number_format_num: Obj,
    pub number_to_string: Obj,
    pub integer_validated: Obj,
    pub float_validated: Obj,
    pub decimal_validated: Obj,
    pub decimal_format_num: Obj,
    pub decimal_to_string: Obj,
    pub boolean_de: Obj,
    pub temporal_ser: Obj,
    pub temporal_de: Obj,
    pub naive_de: Obj,
    pub aware_de: Obj,
    pub dt_make: Obj,
    pub time_make: Obj,
    pub date_make: Obj,
    pub timedelta_ser: Obj,
    pub timedelta_de: Obj,
    pub mapping_ser: Obj,
    pub mapping_de: Obj,
    pub list_ser: Obj,
    pub list_de: Obj,
    pub tuple_ser: Obj,
    pub tuple_de: Obj,
    pub nested_ser: Obj,
    pub nested_de: Obj,
    pub nested_schema_prop: Obj,
    pub nested_test_collection: Obj,
    pub nested_load: Obj,
    pub pluck_ser: Obj,
    pub pluck_de: Obj,
    pub pluck_fdk_prop: Obj,
    pub ip_ser: Obj,
    pub ip_de: Obj,
    pub ipi_ser: Obj,
    pub ipi_de: Obj,
    pub enum_ser: Obj,
    pub enum_de: Obj,
    pub method_ser: Obj,
    pub method_de: Obj,
    pub function_ser: Obj,
    pub function_de: Obj,
    pub constant_ser: Obj,
    pub constant_de: Obj,
    pub constant_validate_missing: Obj,

    // serialization / deserialization functions of the temporal fields
    pub sf_dt_iso: Obj,
    pub sf_rfc: Obj,
    pub sf_timestamp: Obj,
    pub sf_timestamp_ms: Obj,
    pub df_dt_iso: Obj,
    pub df_rfc: Obj,
    pub df_timestamp: Obj,
    pub df_timestamp_ms: Obj,
    pub sf_time_iso: Obj,
    pub df_time_iso: Obj,
    pub sf_date_iso: Obj,
    pub df_date_iso: Obj,

    // utils
    pub utils_is_generator: Obj,
    pub utils_get_value: Obj,
    pub utils_ensure_text_type: Obj,
    pub utils_timedelta_to_us: Obj,

    // validators: (class, __call__, _format_error)
    pub v_and: Obj,
    pub v_and_call: Obj,
    pub v_range: Obj,
    pub v_range_call: Obj,
    pub v_range_fmt: Obj,
    pub v_length: Obj,
    pub v_length_call: Obj,
    pub v_length_fmt: Obj,
    pub v_equal: Obj,
    pub v_equal_call: Obj,
    pub v_equal_fmt: Obj,
    pub v_regexp: Obj,
    pub v_regexp_call: Obj,
    pub v_regexp_fmt: Obj,
    pub v_predicate: Obj,
    pub v_predicate_call: Obj,
    pub v_predicate_fmt: Obj,
    pub v_noneof: Obj,
    pub v_noneof_call: Obj,
    pub v_noneof_fmt: Obj,
    pub v_oneof: Obj,
    pub v_oneof_call: Obj,
    pub v_oneof_fmt: Obj,
    pub v_containsonly: Obj,
    pub v_containsonly_call: Obj,
    pub v_containsonly_fmt: Obj,
    pub v_containsnoneof: Obj,
    pub v_containsnoneof_call: Obj,
    pub v_containsnoneof_fmt: Obj,
    pub v_url: Obj,
    pub v_url_call: Obj,
    pub v_url_fmt: Obj,
    pub v_url_regex: Obj, // the RegexMemoizer instance / callable used by URL.__call__
    pub v_email: Obj,
    pub v_email_call: Obj,
    pub v_email_fmt: Obj,

    // stdlib
    pub uuid_cls: Obj,
    pub uuid_str: Obj,
    pub safe_uuid_unknown: Obj,
    pub ipv4addr: Obj,
    pub ipv6addr: Obj,
    pub ipv4iface: Obj,
    pub ipv6iface: Obj,
    pub ip_address: Obj,
    pub ip_interface: Obj,
    pub ipv4_str: Obj,
    pub ipv6_str: Obj,
    pub base_compressed: Obj, // _BaseAddress.compressed property
    pub ipv4_explode: Obj,    // _BaseV4._explode_shorthand_ip_string
    pub datetime_cls: Obj,
    pub date_cls: Obj,
    pub time_cls: Obj,
    pub timedelta_cls: Obj,
    pub timezone_cls: Obj,
    pub utc: Obj,
    pub decimal_cls: Obj,
    pub decimal_invalid_op: Obj,
    pub builtin_zip: Obj,
    pub zip_longest: Obj,

    // cached kwnames tuples
    pub kw_many: Py<PyTuple>,
    pub kw_many_partial_unknown: Py<PyTuple>,
    pub kw_partial_many_unknown: Py<PyTuple>,
    pub kw_accessor: Py<PyTuple>,
    pub kw_data_key: Py<PyTuple>,
    pub kw_partial: Py<PyTuple>,
    pub kw_many_kw: Py<PyTuple>,
    pub kw_unknown_partial: Py<PyTuple>,
    pub kw_many_partial: Py<PyTuple>,
    pub kw_data_valid_data: Py<PyTuple>,
    pub kw_valid_data: Py<PyTuple>,
}

pub static GLOBALS: PyOnceLock<G> = PyOnceLock::new();

#[inline]
pub fn g(py: Python<'_>) -> Option<&'static G> {
    GLOBALS.get(py)
}

fn kw(py: Python<'_>, names: &[&str]) -> PyResult<Py<PyTuple>> {
    Ok(PyTuple::new(py, names.iter().map(|n| PyString::intern(py, n)))?.unbind())
}

pub fn build(py: Python<'_>, m: &Bound<'_, PyAny>) -> PyResult<G> {
    // `m` is a dict of module objects passed from marshmallow/__init__.py
    let get = |name: &str| -> PyResult<Bound<'_, PyAny>> { m.get_item(name) };
    let schema = get("schema")?;
    let fields = get("fields")?;
    let validate = get("validate")?;
    let utils = get("utils")?;
    let constants = get("constants")?;
    let exceptions = get("exceptions")?;

    let a = |o: &Bound<'_, PyAny>, n: &str| -> PyResult<Obj> { Ok(o.getattr(n)?.unbind()) };
    let cls = |n: &str| -> PyResult<Bound<'_, PyAny>> { fields.getattr(n) };
    let vcls = |n: &str| -> PyResult<Bound<'_, PyAny>> { validate.getattr(n) };

    let schema_cls = schema.getattr("Schema")?;
    let field = cls("Field")?;
    let string = cls("String")?;
    let uuidf = cls("UUID")?;
    let number = cls("Number")?;
    let integer = cls("Integer")?;
    let float = cls("Float")?;
    let decimal = cls("Decimal")?;
    let boolean = cls("Boolean")?;
    let temporal = fields.getattr("_TemporalField")?;
    let datetime_f = cls("DateTime")?;
    let naive = cls("NaiveDateTime")?;
    let aware = cls("AwareDateTime")?;
    let time_f = cls("Time")?;
    let date_f = cls("Date")?;
    let timedelta_f = cls("TimeDelta")?;
    let mapping_f = cls("Mapping")?;
    let list_f = cls("List")?;
    let tuple_f = cls("Tuple")?;
    let nested_f = cls("Nested")?;
    let pluck_f = cls("Pluck")?;
    let ip_f = cls("IP")?;
    let ipi_f = cls("IPInterface")?;
    let enum_f = cls("Enum")?;
    let method_f = cls("Method")?;
    let function_f = cls("Function")?;
    let constant_f = cls("Constant")?;

    let builtins = py.import("builtins")?;
    let uuid_mod = py.import("uuid")?;
    let ipaddress = py.import("ipaddress")?;
    let datetime = py.import("datetime")?;
    let decimal_mod = py.import("decimal")?;
    let itertools = py.import("itertools")?;
    let cabc = py.import("collections.abc")?;
    let numbers = py.import("numbers")?;

    let sf_dt = datetime_f.getattr("SERIALIZATION_FUNCS")?;
    let df_dt = datetime_f.getattr("DESERIALIZATION_FUNCS")?;
    let sf_t = time_f.getattr("SERIALIZATION_FUNCS")?;
    let df_t = time_f.getattr("DESERIALIZATION_FUNCS")?;
    let sf_d = date_f.getattr("SERIALIZATION_FUNCS")?;
    let df_d = date_f.getattr("DESERIALIZATION_FUNCS")?;

    let fallback = py.import("builtins")?.getattr("object")?.call0()?;

    let url = vcls("URL")?;
    let base_addr = ipaddress.getattr("_BaseAddress")?;
    let base_v4 = ipaddress.getattr("_BaseV4")?;

    Ok(G {
        missing: a(&constants, "missing")?,
        validation_error: a(&exceptions, "ValidationError")?,
        schema_key: PyString::intern(py, "_schema").into_any().unbind(),
        raise_: a(&constants, "RAISE")?,
        include: a(&constants, "INCLUDE")?,
        exclude: a(&constants, "EXCLUDE")?,
        fallback: fallback.unbind(),
        abc_mapping: a(&cabc, "Mapping")?,
        abc_sequence: a(&cabc, "Sequence")?,
        numbers_integral: a(&numbers, "Integral")?,

        s_dump: a(&schema_cls, "dump")?,
        s_load: a(&schema_cls, "load")?,
        s_do_load: a(&schema_cls, "_do_load")?,
        s_serialize: a(&schema_cls, "_serialize")?,
        s_deserialize: a(&schema_cls, "_deserialize")?,
        s_invoke_dump: a(&schema_cls, "_invoke_dump_processors")?,
        s_invoke_load: a(&schema_cls, "_invoke_load_processors")?,
        s_invoke_field_validators: a(&schema_cls, "_invoke_field_validators")?,
        s_invoke_schema_validators: a(&schema_cls, "_invoke_schema_validators")?,
        s_invoke_processors: a(&schema_cls, "_invoke_processors")?,
        s_run_validator: a(&schema_cls, "_run_validator")?,
        s_call_and_store: a(&schema_cls, "_call_and_store")?,
        s_get_attribute: a(&schema_cls, "get_attribute")?,
        s_handle_error: a(&schema_cls, "handle_error")?,

        f_serialize: a(&field, "serialize")?,
        f_deserialize: a(&field, "deserialize")?,
        f_get_value: a(&field, "get_value")?,
        f_validate_missing: a(&field, "_validate_missing")?,
        f_make_error: a(&field, "make_error")?,
        f_validate: a(&field, "_validate")?,
        f_validate_all: a(&field, "_validate_all")?,
        f_base_serialize: a(&field, "_serialize")?,
        f_base_deserialize: a(&field, "_deserialize")?,

        string_ser: a(&string, "_serialize")?,
        string_de: a(&string, "_deserialize")?,
        uuid_ser: a(&uuidf, "_serialize")?,
        uuid_de: a(&uuidf, "_deserialize")?,
        uuid_validated: a(&uuidf, "_validated")?,
        number_ser: a(&number, "_serialize")?,
        number_de: a(&number, "_deserialize")?,
        number_validated: a(&number, "_validated")?,
        number_format_num: a(&number, "_format_num")?,
        number_to_string: a(&number, "_to_string")?,
        integer_validated: a(&integer, "_validated")?,
        float_validated: a(&float, "_validated")?,
        decimal_validated: a(&decimal, "_validated")?,
        decimal_format_num: a(&decimal, "_format_num")?,
        decimal_to_string: a(&decimal, "_to_string")?,
        boolean_de: a(&boolean, "_deserialize")?,
        temporal_ser: a(&temporal, "_serialize")?,
        temporal_de: a(&temporal, "_deserialize")?,
        naive_de: a(&naive, "_deserialize")?,
        aware_de: a(&aware, "_deserialize")?,
        dt_make: a(&datetime_f, "_make_object_from_format")?,
        time_make: a(&time_f, "_make_object_from_format")?,
        date_make: a(&date_f, "_make_object_from_format")?,
        timedelta_ser: a(&timedelta_f, "_serialize")?,
        timedelta_de: a(&timedelta_f, "_deserialize")?,
        mapping_ser: a(&mapping_f, "_serialize")?,
        mapping_de: a(&mapping_f, "_deserialize")?,
        list_ser: a(&list_f, "_serialize")?,
        list_de: a(&list_f, "_deserialize")?,
        tuple_ser: a(&tuple_f, "_serialize")?,
        tuple_de: a(&tuple_f, "_deserialize")?,
        nested_ser: a(&nested_f, "_serialize")?,
        nested_de: a(&nested_f, "_deserialize")?,
        nested_schema_prop: a(&nested_f, "schema")?,
        nested_test_collection: a(&nested_f, "_test_collection")?,
        nested_load: a(&nested_f, "_load")?,
        pluck_ser: a(&pluck_f, "_serialize")?,
        pluck_de: a(&pluck_f, "_deserialize")?,
        pluck_fdk_prop: a(&pluck_f, "_field_data_key")?,
        ip_ser: a(&ip_f, "_serialize")?,
        ip_de: a(&ip_f, "_deserialize")?,
        ipi_ser: a(&ipi_f, "_serialize")?,
        ipi_de: a(&ipi_f, "_deserialize")?,
        enum_ser: a(&enum_f, "_serialize")?,
        enum_de: a(&enum_f, "_deserialize")?,
        method_ser: a(&method_f, "_serialize")?,
        method_de: a(&method_f, "_deserialize")?,
        function_ser: a(&function_f, "_serialize")?,
        function_de: a(&function_f, "_deserialize")?,
        constant_ser: a(&constant_f, "_serialize")?,
        constant_de: a(&constant_f, "_deserialize")?,
        constant_validate_missing: a(&constant_f, "_validate_missing")?,

        sf_dt_iso: sf_dt.get_item("iso")?.unbind(),
        sf_rfc: sf_dt.get_item("rfc")?.unbind(),
        sf_timestamp: sf_dt.get_item("timestamp")?.unbind(),
        sf_timestamp_ms: sf_dt.get_item("timestamp_ms")?.unbind(),
        df_dt_iso: df_dt.get_item("iso")?.unbind(),
        df_rfc: df_dt.get_item("rfc")?.unbind(),
        df_timestamp: df_dt.get_item("timestamp")?.unbind(),
        df_timestamp_ms: df_dt.get_item("timestamp_ms")?.unbind(),
        sf_time_iso: sf_t.get_item("iso")?.unbind(),
        df_time_iso: df_t.get_item("iso")?.unbind(),
        sf_date_iso: sf_d.get_item("iso")?.unbind(),
        df_date_iso: df_d.get_item("iso")?.unbind(),

        utils_is_generator: a(&utils, "is_generator")?,
        utils_get_value: a(&utils, "get_value")?,
        utils_ensure_text_type: a(&utils, "ensure_text_type")?,
        utils_timedelta_to_us: a(&utils, "timedelta_to_microseconds")?,

        v_and: vcls("And")?.unbind(),
        v_and_call: a(&vcls("And")?, "__call__")?,
        v_range: vcls("Range")?.unbind(),
        v_range_call: a(&vcls("Range")?, "__call__")?,
        v_range_fmt: a(&vcls("Range")?, "_format_error")?,
        v_length: vcls("Length")?.unbind(),
        v_length_call: a(&vcls("Length")?, "__call__")?,
        v_length_fmt: a(&vcls("Length")?, "_format_error")?,
        v_equal: vcls("Equal")?.unbind(),
        v_equal_call: a(&vcls("Equal")?, "__call__")?,
        v_equal_fmt: a(&vcls("Equal")?, "_format_error")?,
        v_regexp: vcls("Regexp")?.unbind(),
        v_regexp_call: a(&vcls("Regexp")?, "__call__")?,
        v_regexp_fmt: a(&vcls("Regexp")?, "_format_error")?,
        v_predicate: vcls("Predicate")?.unbind(),
        v_predicate_call: a(&vcls("Predicate")?, "__call__")?,
        v_predicate_fmt: a(&vcls("Predicate")?, "_format_error")?,
        v_noneof: vcls("NoneOf")?.unbind(),
        v_noneof_call: a(&vcls("NoneOf")?, "__call__")?,
        v_noneof_fmt: a(&vcls("NoneOf")?, "_format_error")?,
        v_oneof: vcls("OneOf")?.unbind(),
        v_oneof_call: a(&vcls("OneOf")?, "__call__")?,
        v_oneof_fmt: a(&vcls("OneOf")?, "_format_error")?,
        v_containsonly: vcls("ContainsOnly")?.unbind(),
        v_containsonly_call: a(&vcls("ContainsOnly")?, "__call__")?,
        v_containsonly_fmt: a(&vcls("ContainsOnly")?, "_format_error")?,
        v_containsnoneof: vcls("ContainsNoneOf")?.unbind(),
        v_containsnoneof_call: a(&vcls("ContainsNoneOf")?, "__call__")?,
        v_containsnoneof_fmt: a(&vcls("ContainsNoneOf")?, "_format_error")?,
        v_url: url.clone().unbind(),
        v_url_call: a(&url, "__call__")?,
        v_url_fmt: a(&url, "_format_error")?,
        v_url_regex: a(&url, "_regex")?,
        v_email: vcls("Email")?.unbind(),
        v_email_call: a(&vcls("Email")?, "__call__")?,
        v_email_fmt: a(&vcls("Email")?, "_format_error")?,

        uuid_cls: a(&uuid_mod, "UUID")?,
        uuid_str: a(&uuid_mod.getattr("UUID")?, "__str__")?,
        safe_uuid_unknown: uuid_mod.getattr("SafeUUID")?.getattr("unknown")?.unbind(),
        ipv4addr: a(&ipaddress, "IPv4Address")?,
        ipv6addr: a(&ipaddress, "IPv6Address")?,
        ipv4iface: a(&ipaddress, "IPv4Interface")?,
        ipv6iface: a(&ipaddress, "IPv6Interface")?,
        ip_address: a(&ipaddress, "ip_address")?,
        ip_interface: a(&ipaddress, "ip_interface")?,
        ipv4_str: a(&ipaddress.getattr("IPv4Address")?, "__str__")?,
        ipv6_str: a(&ipaddress.getattr("IPv6Address")?, "__str__")?,
        base_compressed: a(&base_addr, "compressed")?,
        ipv4_explode: a(&base_v4, "_explode_shorthand_ip_string")?,
        datetime_cls: a(&datetime, "datetime")?,
        date_cls: a(&datetime, "date")?,
        time_cls: a(&datetime, "time")?,
        timedelta_cls: a(&datetime, "timedelta")?,
        timezone_cls: a(&datetime, "timezone")?,
        utc: datetime.getattr("timezone")?.getattr("utc")?.unbind(),
        decimal_cls: a(&decimal_mod, "Decimal")?,
        decimal_invalid_op: a(&decimal_mod, "InvalidOperation")?,
        builtin_zip: a(&builtins, "zip")?,
        zip_longest: a(&itertools, "zip_longest")?,

        kw_many: kw(py, &["many"])?,
        kw_many_partial_unknown: kw(py, &["many", "partial", "unknown"])?,
        kw_partial_many_unknown: kw(py, &["partial", "many", "unknown"])?,
        kw_accessor: kw(py, &["accessor"])?,
        kw_data_key: kw(py, &["data_key"])?,
        kw_partial: kw(py, &["partial"])?,
        kw_many_kw: kw(py, &["many"])?,
        kw_unknown_partial: kw(py, &["unknown", "partial"])?,
        kw_many_partial: kw(py, &["many", "partial"])?,
        kw_data_valid_data: kw(py, &["data", "valid_data"])?,
        kw_valid_data: kw(py, &["valid_data"])?,
    })
}
