use eqinvoice::Error;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use pyo3::wrap_pyfunction;

use crate::bridge::Bridge;
use crate::classes::{class, exception};

const UNAVAILABLE: &str = "SriUnavailable";
const INVALID: &str = "VoucherInvalid";
const REFUSED: &str = "CredentialRefused";
const UNSIGNABLE: &str = "PdfRefused";
const UNSTAMPED: &str = "TimestampUnavailable";

/// The exception Python raises for an error of the library.
pub fn raised(py: Python<'_>, error: Error) -> PyErr {
    let raise = || -> PyResult<PyErr> {
        let held = match &error {
            Error::SriUnavailable(reason) => class(py, UNAVAILABLE)?.call1((reason,))?,
            Error::VoucherInvalid(reason) => class(py, INVALID)?.call1((reason,))?,
            Error::CredentialRefused { problem, reason } => {
                class(py, REFUSED)?.call1((problem.to_python(py)?, reason))?
            }
            Error::AssetInvalid(reason) => return Ok(PyValueError::new_err(reason.clone())),
            Error::PdfRefused(reason) => class(py, UNSIGNABLE)?.call1((reason,))?,
            Error::TimestampUnavailable(reason) => class(py, UNSTAMPED)?.call1((reason,))?,
        };
        Ok(PyErr::from_value(held))
    };
    raise().unwrap_or_else(|broken| broken)
}

/// Turns the library's results into Python's.
pub trait Raise<T> {
    fn raise(self, py: Python<'_>) -> PyResult<T>;
}

impl<T> Raise<T> for eqinvoice::Result<T> {
    fn raise(self, py: Python<'_>) -> PyResult<T> {
        self.map_err(|error| raised(py, error))
    }
}

#[pyfunction]
#[pyo3(text_signature = "(self, problem, reason)")]
fn refuse(refusal: &Bound<'_, PyAny>, problem: Bound<'_, PyAny>, reason: &str) -> PyResult<()> {
    refusal.py().get_type::<PyRuntimeError>().call_method1("__init__", (refusal, reason))?;
    refusal.setattr("problem", problem)
}

pub fn define_errors(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    let members = |doc: &str| -> PyResult<Bound<'_, PyDict>> {
        let members = PyDict::new(py);
        members.set_item("__doc__", doc)?;
        Ok(members)
    };
    let runtime = py.get_type::<PyRuntimeError>();
    exception(
        module,
        UNAVAILABLE,
        &runtime,
        members("The SRI could not be reached or failed; the same voucher can be sent again.")?,
    )?;
    exception(
        module,
        INVALID,
        &py.get_type::<PyValueError>(),
        members("The voucher does not satisfy the SRI's rules, or the document holds none.")?,
    )?;
    exception(
        module,
        UNSIGNABLE,
        &py.get_type::<PyValueError>(),
        members("The PDF cannot be read, or cannot be signed as asked.")?,
    )?;
    exception(
        module,
        UNSTAMPED,
        &runtime,
        members("The timestamping authority gave no timestamp; it can be asked again.")?,
    )?;
    let refusal = members("The signature cannot sign, and problem says why.")?;
    let begin = wrap_pyfunction!(refuse, module)?;
    refusal
        .set_item("__init__", py.import("functools")?.getattr("partialmethod")?.call1((begin,))?)?;
    exception(module, REFUSED, &runtime, refusal)
}
