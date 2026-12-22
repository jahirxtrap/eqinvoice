use std::path::PathBuf;

use eqinvoice::Issued;
use eqinvoice::ride::{self, ImageLogo, Labels, Layout, Logo, MarkLogo};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use crate::bridge::{Bridge, Held, unexpected};
use crate::classes::{Record, class};
use crate::errors::Raise;

impl Bridge for Logo {
    fn annotation() -> String {
        "Logo".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Self::Image(held) => held.to_python(py),
            Self::Mark(held) => held.to_python(py),
        }
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let is = |name| held.is_instance(&class(held.py(), name)?);
        if is(MarkLogo::NAME)? {
            MarkLogo::from_python(held).map(Self::Mark)
        } else if is(ImageLogo::NAME)? {
            ImageLogo::from_python(held).map(Self::Image)
        } else {
            Err(unexpected(held, "ImageLogo or MarkLogo"))
        }
    }
}

/// The labels are the JSON object a caller edits: a dict of str to str or to dicts of them.
impl Bridge for Labels {
    fn annotation() -> String {
        "Labels".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let written = serde_json::to_string(self)
            .map_err(|broken| PyValueError::new_err(broken.to_string()))?;
        py.import("json")?.call_method1("loads", (written,))
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let py = held.py();
        let written: String = py.import("json")?.call_method1("dumps", (held,))?.extract()?;
        let read = serde_json::from_str(&written)
            .map_err(|broken| PyValueError::new_err(broken.to_string()))?;
        Self::from_json(read).raise(py)
    }
}

/// The printed copy of an authorized voucher (RIDE), as a PDF.
#[pyfunction]
#[pyo3(signature = (issued, layout=Held(Layout::Page), logo=None, labels=None))]
pub fn render<'py>(
    py: Python<'py>,
    issued: Held<Issued>,
    layout: Held<Layout>,
    logo: Option<Held<Logo>>,
    labels: Option<Held<Labels>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let printed = py
        .detach(|| {
            let (logo, labels) = (logo.as_ref(), labels.as_ref());
            ride::render(&issued.0, layout.0, logo.map(|held| &held.0), labels.map(|held| &held.0))
        })
        .raise(py)?;
    Ok(PyBytes::new(py, &printed))
}

/// The Spanish words the SRI prints.
#[pyfunction]
pub fn default_labels() -> Held<Labels> {
    Held(ride::default_labels().clone())
}

/// A labels file of the same shape as the default one.
#[pyfunction]
pub fn read_labels(py: Python<'_>, path: PathBuf) -> PyResult<Held<Labels>> {
    ride::read_labels(&path).raise(py).map(Held)
}
