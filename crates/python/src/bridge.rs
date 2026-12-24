use std::path::PathBuf;
use std::str::FromStr;

use eqinvoice::{Decimal, admitted};
use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, ZonedDateTime};
use pyo3::IntoPyObjectExt;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyInt, PyString, PyTuple};

const INSTANT: &str = "%Y-%m-%dT%H:%M:%S%.f%:z";
const UTC_INSTANT: &str = "%Y-%m-%dT%H:%M:%S%.f+00:00";

/// A value both languages hold, under the type Python knows it by.
pub trait Bridge: Sized {
    fn annotation() -> String;
    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>>;
    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self>;
}

/// A bridged value as an argument or an answer of a function.
pub struct Held<T>(pub T);

impl<'py, T: Bridge> FromPyObject<'_, 'py> for Held<T> {
    type Error = PyErr;

    fn extract(held: Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        T::from_python(&held).map(Self)
    }
}

impl<'py, T: Bridge> IntoPyObject<'py> for Held<T> {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> PyResult<Self::Output> {
        self.0.to_python(py)
    }
}

pub fn unexpected(held: &Bound<'_, PyAny>, wanted: &str) -> PyErr {
    let found = held.get_type().name().map(|name| name.to_string()).unwrap_or_default();
    PyTypeError::new_err(format!("expected {wanted}, not {found}"))
}

fn from_module<'py>(py: Python<'py>, module: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(module)?.getattr(name)
}

impl Bridge for String {
    fn annotation() -> String {
        "str".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(PyString::new(py, self).into_any())
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        held.extract().map_err(|_| unexpected(held, "str"))
    }
}

impl Bridge for bool {
    fn annotation() -> String {
        "bool".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.into_bound_py_any(py)
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        held.extract().map_err(|_| unexpected(held, "bool"))
    }
}

macro_rules! bridge_number {
    ($number:ty as $name:literal) => {
        impl Bridge for $number {
            fn annotation() -> String {
                $name.to_owned()
            }

            fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
                self.into_bound_py_any(py)
            }

            fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
                held.extract().map_err(|_| unexpected(held, $name))
            }
        }
    };
}

bridge_number!(u64 as "int");
bridge_number!(f64 as "float");

impl Bridge for Decimal {
    fn annotation() -> String {
        "Decimal".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        from_module(py, "decimal", "Decimal")?.call1((self.to_string(),))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let py = held.py();
        let written: String = if held.is_instance_of::<PyInt>() {
            held.str()?.extract()?
        } else if held.is_instance(&from_module(py, "decimal", "Decimal")?)? {
            held.call_method1(intern!(py, "__format__"), ("f",))?.extract()?
        } else {
            return Err(unexpected(held, "Decimal"));
        };
        let read = Decimal::from_str(&written)
            .map_err(|broken| PyValueError::new_err(format!("{written} is no amount: {broken}")))?;
        admitted(read).map_err(|broken| PyValueError::new_err(broken.to_string()))
    }
}

impl Bridge for Date {
    fn annotation() -> String {
        "date".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        from_module(py, "datetime", "date")?.call1((self.year(), self.month(), self.day()))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let part = |name| -> PyResult<i16> {
            held.getattr(name)?.extract().map_err(|_| unexpected(held, "date"))
        };
        let read =
            || -> PyResult<(i16, i16, i16)> { Ok((part("year")?, part("month")?, part("day")?)) };
        let (year, month, day) = read().map_err(|_| unexpected(held, "date"))?;
        let narrow = |value| i8::try_from(value).unwrap_or_default();
        Date::new(year, narrow(month), narrow(day))
            .map_err(|broken| PyValueError::new_err(broken.to_string()))
    }
}

impl Bridge for Timestamp {
    fn annotation() -> String {
        "datetime".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let written = self.strftime(UTC_INSTANT).to_string();
        from_module(py, "datetime", "datetime")?.call_method1("fromisoformat", (written,))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let py = held.py();
        if !held.is_instance(&from_module(py, "datetime", "datetime")?)? {
            return Err(unexpected(held, "datetime"));
        }
        let utc = from_module(py, "datetime", "UTC")?;
        let written: String =
            held.call_method1("astimezone", (utc,))?.call_method0("isoformat")?.extract()?;
        written.parse().map_err(|broken: jiff::Error| PyValueError::new_err(broken.to_string()))
    }
}

impl Bridge for ZonedDateTime {
    fn annotation() -> String {
        "datetime".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let written = self.strftime(INSTANT).to_string();
        from_module(py, "datetime", "datetime")?.call_method1("fromisoformat", (written,))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let instant = Timestamp::from_python(held)?;
        let offset = held.call_method0("utcoffset")?;
        let seconds = if offset.is_none() {
            0.0
        } else {
            offset.call_method0("total_seconds")?.extract::<f64>()?
        };
        let zone = Offset::from_seconds(seconds as i32)
            .map_err(|broken| PyValueError::new_err(broken.to_string()))?;
        Ok(instant.to_zoned_datetime(TimeZone::fixed(zone)))
    }
}

impl Bridge for PathBuf {
    fn annotation() -> String {
        "Path".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        from_module(py, "pathlib", "Path")?.call1((self.as_os_str(),))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        held.extract().map_err(|_| unexpected(held, "Path"))
    }
}

impl<T: Bridge> Bridge for Option<T> {
    fn annotation() -> String {
        format!("{} | None", T::annotation())
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Some(held) => held.to_python(py),
            None => Ok(py.None().into_bound(py)),
        }
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        if held.is_none() { Ok(None) } else { T::from_python(held).map(Some) }
    }
}

impl<T: Bridge> Bridge for Vec<T> {
    fn annotation() -> String {
        format!("tuple[{}, ...]", T::annotation())
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let held = self.iter().map(|item| item.to_python(py)).collect::<PyResult<Vec<_>>>()?;
        Ok(PyTuple::new(py, held)?.into_any())
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        if held.is_instance_of::<PyString>() {
            return Err(unexpected(held, &Self::annotation()));
        }
        held.try_iter()
            .map_err(|_| unexpected(held, &Self::annotation()))?
            .map(|item| T::from_python(&item?))
            .collect()
    }
}

impl Bridge for Vec<u8> {
    fn annotation() -> String {
        "bytes".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(PyBytes::new(py, self).into_any())
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        held.extract().map_err(|_| unexpected(held, "bytes"))
    }
}

impl Bridge for (String, String) {
    fn annotation() -> String {
        "tuple[str, str]".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(PyTuple::new(py, [&self.0, &self.1])?.into_any())
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        held.extract().map_err(|_| unexpected(held, "tuple[str, str]"))
    }
}
