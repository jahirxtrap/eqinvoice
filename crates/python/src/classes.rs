use pyo3::exceptions::{PyRuntimeError, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyCFunction, PyDict, PyTuple, PyType};

use crate::bridge::Bridge;

pub const PACKAGE: &str = "eqinvoice";

static CLASSES: PyOnceLock<Py<PyDict>> = PyOnceLock::new();

fn classes(py: Python<'_>) -> PyResult<&Bound<'_, PyDict>> {
    let held = CLASSES.get_or_try_init(py, || {
        let known = PyDict::new(py);
        for (module, name) in [
            ("datetime", "date"),
            ("datetime", "datetime"),
            ("decimal", "Decimal"),
            ("pathlib", "Path"),
            ("typing", "Any"),
        ] {
            known.set_item(name, py.import(module)?.getattr(name)?)?;
        }
        Ok::<_, PyErr>(known.unbind())
    })?;
    Ok(held.bind(py))
}

/// The Python class of that name.
pub fn class<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    classes(py)?
        .get_item(name)?
        .ok_or_else(|| PyRuntimeError::new_err(format!("{name} is not defined yet")))
}

/// Keeps a class under its name, for the annotations and the values that need it.
pub fn define(module: &Bound<'_, PyModule>, name: &str, held: &Bound<'_, PyAny>) -> PyResult<()> {
    classes(module.py())?.set_item(name, held)?;
    module.add(name, held)
}

/// The type an annotation names.
pub fn typed<'py>(py: Python<'py>, annotation: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("builtins")?.call_method1("eval", (annotation, classes(py)?))
}

/// An enumeration whose members are the text of their codes.
pub fn enumeration(
    module: &Bound<'_, PyModule>,
    name: &str,
    members: Vec<(String, &str)>,
) -> PyResult<()> {
    let py = module.py();
    let options = [("module", module.name()?)].into_py_dict(py)?;
    let held = py.import("enum")?.getattr("StrEnum")?.call((name, members), Some(&options))?;
    define(module, name, &held)
}

/// The name of a variant as Python writes a constant.
pub fn constant(variant: &str) -> String {
    let mut written = String::new();
    for (at, held) in variant.char_indices() {
        if at > 0 && held.is_uppercase() {
            written.push('_');
        }
        written.push(held.to_ascii_uppercase());
    }
    written
}

macro_rules! enumerations {
    ($module:expr, $($held:ident),+ $(,)?) => {
        $({
            let members = $held::ALL
                .iter()
                .map(|held| ($crate::classes::constant(held.variant()), held.code()))
                .collect();
            $crate::classes::enumeration($module, stringify!($held), members)?;
        })+
    };
}

macro_rules! bridge_codes {
    ($($path:path as $name:literal),+ $(,)?) => {
        $(impl $crate::bridge::Bridge for $path {
            fn annotation() -> String {
                $name.to_owned()
            }

            fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
                $crate::classes::class(py, $name)?.call1((self.code(),))
            }

            fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
                let code: String =
                    held.extract().map_err(|_| $crate::bridge::unexpected(held, $name))?;
                Self::from_code(&code).ok_or_else(|| {
                    pyo3::exceptions::PyValueError::new_err(format!(
                        "'{code}' is not a valid {}", $name
                    ))
                })
            }
        })+
    };
}

/// One field of a record: its name, its type and what it is when it is not given.
pub struct Field<'py> {
    pub name: &'static str,
    pub annotation: String,
    pub default: Option<Bound<'py, PyAny>>,
}

impl<'py> Field<'py> {
    pub fn of<S, T: Bridge>(
        name: &'static str,
        _: fn(&S) -> &T,
        default: Option<Bound<'py, PyAny>>,
    ) -> Self {
        Self { name, annotation: T::annotation(), default }
    }
}

/// A struct Python knows as a frozen dataclass.
pub trait Record: Sized {
    const NAME: &'static str;
    const DOC: &'static str;
    const BASE: Option<&'static str>;

    fn fields(py: Python<'_>) -> PyResult<Vec<Field<'_>>>;
    fn values<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyAny>>>;
    fn read(held: &Bound<'_, PyAny>) -> PyResult<Self>;
}

pub fn misplaced(record: &str, field: &str, broken: PyErr, py: Python<'_>) -> PyErr {
    let reason = format!("{record}.{field}: {}", broken.value(py));
    if broken.is_instance_of::<PyTypeError>(py) {
        PyTypeError::new_err(reason)
    } else {
        pyo3::exceptions::PyValueError::new_err(reason)
    }
}

pub fn build<'py, T: Record>(held: &T, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    class(py, T::NAME)?.call1(PyTuple::new(py, held.values(py)?)?)
}

pub fn read<T: Record>(held: &Bound<'_, PyAny>) -> PyResult<T> {
    if !held.is_instance(&class(held.py(), T::NAME)?)? {
        return Err(crate::bridge::unexpected(held, T::NAME));
    }
    T::read(held)
}

macro_rules! default_of {
    ($py:ident) => {{
        let _ = $py;
        None
    }};
    ($py:ident, $default:expr) => {
        Some($crate::bridge::Bridge::to_python(&$default, $py)?)
    };
}

/// The record of a struct: its fields in order, those with a value taking it by default.
macro_rules! record {
    (
        $(#[doc = $doc:literal])?
        $core:path as $name:literal $(, inside $within:ident: $base:path)? {
            $($field:ident: $type:ty $(= $default:expr)?),+ $(,)?
        }
    ) => {
        impl $crate::classes::Record for $core {
            const NAME: &'static str = $name;
            const DOC: &'static str = concat!($($doc)?);
            const BASE: Option<&'static str> =
                $crate::classes::first(&[$(<$base as $crate::classes::Record>::NAME)?]);

            fn fields(py: Python<'_>) -> PyResult<Vec<$crate::classes::Field<'_>>> {
                Ok(vec![$($crate::classes::Field::of(
                    stringify!($field),
                    |held: &$core| -> &$type { &held.$field },
                    $crate::classes::default_of!(py $(, { let given: $type = $default; given })?),
                )),+])
            }

            fn values<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyAny>>> {
                let mut values = Vec::new();
                $(values.extend($crate::classes::Record::values(&self.$within, py)?);)?
                $(values.push($crate::bridge::Bridge::to_python(&self.$field, py)?);)+
                Ok(values)
            }

            fn read(held: &Bound<'_, PyAny>) -> PyResult<Self> {
                Ok(Self {
                    $($within: $crate::classes::Record::read(held)?,)?
                    $($field: $crate::bridge::Bridge::from_python(
                        &held.getattr(stringify!($field))?
                    ).map_err(|broken| $crate::classes::misplaced(
                        $name, stringify!($field), broken, held.py()
                    ))?),+
                })
            }
        }

        impl $crate::bridge::Bridge for $core {
            fn annotation() -> String {
                $name.to_owned()
            }

            fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
                $crate::classes::build(self, py)
            }

            fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
                $crate::classes::read(held)
            }
        }
    };
}

pub const fn first(names: &[&'static str]) -> Option<&'static str> {
    match names {
        [first, ..] => Some(first),
        [] => None,
    }
}

pub(crate) use {bridge_codes, default_of, enumerations, record};

/// A dataclass with its fields, its properties and its methods.
pub struct Definition<'a, 'py> {
    module: &'a Bound<'py, PyModule>,
    members: Bound<'py, PyDict>,
}

impl<'a, 'py> Definition<'a, 'py> {
    pub fn new(module: &'a Bound<'py, PyModule>) -> Self {
        Self { module, members: PyDict::new(module.py()) }
    }

    pub fn property<T: Bridge + 'static, R: Bridge + 'static>(
        self,
        name: &'static std::ffi::CStr,
        read: fn(&T) -> R,
    ) -> PyResult<Self> {
        let py = self.module.py();
        let getter = PyCFunction::new_closure(py, Some(name), None, move |given, _| {
            let held = T::from_python(&given.get_item(0)?)?;
            Ok::<_, PyErr>(read(&held).to_python(given.py())?.unbind())
        })?;
        let property = py.import("builtins")?.getattr("property")?.call1((getter,))?;
        property.setattr("__doc__", R::annotation())?;
        self.members.set_item(name.to_string_lossy(), property)?;
        Ok(self)
    }

    pub fn method(self, name: &str, function: Bound<'py, PyCFunction>) -> PyResult<Self> {
        let functools = self.module.py().import("functools")?;
        self.members.set_item(name, functools.getattr("partialmethod")?.call1((function,))?)?;
        Ok(self)
    }

    pub fn record<T: Record>(self) -> PyResult<()> {
        let py = self.module.py();
        let dataclasses = py.import("dataclasses")?;
        let mut fields = Vec::new();
        for field in T::fields(py)? {
            let kind = typed(py, &field.annotation)?;
            let settings = PyDict::new(py);
            if let Some(default) = field.default {
                settings.set_item("default", default)?;
            }
            let own = dataclasses.getattr("field")?.call((), Some(&settings))?;
            fields.push(PyTuple::new(py, [field.name.into_pyobject(py)?.into_any(), kind, own])?);
        }
        if !T::DOC.is_empty() {
            self.members.set_item("__doc__", T::DOC.trim())?;
        }
        let bases = T::BASE.map(|base| class(py, base)).transpose()?;
        let options = PyDict::new(py);
        options.set_item("frozen", true)?;
        options.set_item("namespace", &self.members)?;
        options.set_item("bases", PyTuple::new(py, bases)?)?;
        let held =
            dataclasses.getattr("make_dataclass")?.call((T::NAME, fields), Some(&options))?;
        held.setattr("__module__", self.module.name()?)?;
        define(self.module, T::NAME, &held)
    }
}

/// A protocol for annotations: whatever answers its calls is one.
pub fn protocol(module: &Bound<'_, PyModule>, name: &str, doc: &'static str) -> PyResult<()> {
    let py = module.py();
    let fill = PyCFunction::new_closure(py, None, None, move |given, _| {
        let members = given.get_item(0)?;
        members.set_item("__module__", PACKAGE)?;
        members.set_item("__doc__", doc)
    })?;
    let bases = PyTuple::new(py, [py.import("typing")?.getattr("Protocol")?])?;
    let held = py.import("types")?.getattr("new_class")?.call1((name, bases, py.None(), fill))?;
    define(module, name, &held)
}

/// An exception class under a base, its members given as a namespace.
pub fn exception<'py>(
    module: &Bound<'py, PyModule>,
    name: &str,
    base: &Bound<'py, PyType>,
    members: Bound<'py, PyDict>,
) -> PyResult<()> {
    let py = module.py();
    members.set_item("__module__", PACKAGE)?;
    let held = py.get_type::<PyType>().call1((name, (base,), members))?;
    define(module, name, &held)
}
