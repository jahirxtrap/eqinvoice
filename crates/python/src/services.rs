use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eqinvoice::{Authorization, Environment, Reception, Registry, Sri, Taxpayer};
use jiff::Timestamp;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

use crate::bridge::{Bridge, Held};
use crate::errors::Raise;

fn wait(seconds: f64) -> PyResult<Duration> {
    Duration::try_from_secs_f64(seconds)
        .map_err(|broken| PyValueError::new_err(format!("{seconds} is no timeout: {broken}")))
}

fn standings<'py>(
    py: Python<'py>,
    held: impl IntoIterator<Item = (String, Authorization)>,
) -> PyResult<Bound<'py, PyDict>> {
    let answers = PyDict::new(py);
    for (key, standing) in held {
        answers.set_item(key, standing.to_python(py)?)?;
    }
    Ok(answers)
}

/// The SRI's web services in one environment, or at another address that answers like them.
#[pyclass(frozen, module = "eqinvoice")]
pub struct SriWebServices(eqinvoice::SriWebServices);

#[pymethods]
impl SriWebServices {
    #[new]
    #[pyo3(signature = (environment, timeout=30.0, host=None))]
    fn new(environment: Held<Environment>, timeout: f64, host: Option<&str>) -> PyResult<Self> {
        let timeout = wait(timeout)?;
        Ok(Self(match host {
            Some(host) => eqinvoice::SriWebServices::at(host, environment.0, timeout),
            None => eqinvoice::SriWebServices::new(environment.0, timeout),
        }))
    }

    #[getter]
    fn environment(&self) -> Held<Environment> {
        Held(self.0.environment)
    }

    fn send(&self, py: Python<'_>, document: Vec<u8>) -> PyResult<Held<Reception>> {
        py.detach(|| self.0.send(&document)).raise(py).map(Held)
    }

    /// How the voucher stands at the authorization service; None while still processing.
    fn authorize(&self, py: Python<'_>, access_key: &str) -> PyResult<Held<Option<Authorization>>> {
        py.detach(|| self.0.authorize(access_key)).raise(py).map(Held)
    }

    /// How each voucher of a lote stands, by its own access key; none while still processing.
    fn authorize_batch<'py>(
        &self,
        py: Python<'py>,
        access_key: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        standings(py, py.detach(|| self.0.authorize_batch(access_key)).raise(py)?)
    }
}

/// An SRI on the spot: it authorizes what it receives and returns a number sent twice.
#[pyclass(frozen, module = "eqinvoice")]
pub struct SimulatedSri {
    sri: eqinvoice::SimulatedSri,
    clock: Option<Py<PyAny>>,
    now: Arc<Mutex<Option<Timestamp>>>,
}

impl SimulatedSri {
    fn read_clock(&self, py: Python<'_>) -> PyResult<()> {
        if let Some(clock) = &self.clock {
            let now = Timestamp::from_python(&clock.bind(py).call0()?)?;
            *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        }
        Ok(())
    }
}

#[pymethods]
impl SimulatedSri {
    #[new]
    #[pyo3(signature = (clock=None))]
    fn new(clock: Option<Py<PyAny>>) -> Self {
        let now: Arc<Mutex<Option<Timestamp>>> = Arc::default();
        let read = now.clone();
        let sri = eqinvoice::SimulatedSri::new(move || {
            read.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or_else(Timestamp::now)
        });
        Self { sri, clock, now }
    }

    fn send(&self, py: Python<'_>, document: Vec<u8>) -> PyResult<Held<Reception>> {
        self.sri.send(&document).raise(py).map(Held)
    }

    fn authorize(&self, py: Python<'_>, access_key: &str) -> PyResult<Held<Option<Authorization>>> {
        self.read_clock(py)?;
        self.sri.authorize(access_key).raise(py).map(Held)
    }

    fn authorize_batch<'py>(
        &self,
        py: Python<'py>,
        access_key: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        self.read_clock(py)?;
        standings(py, self.sri.authorize_batch(access_key).raise(py)?)
    }
}

/// The SRI's public registry of taxpayers, or another address that answers like it.
#[pyclass(frozen, module = "eqinvoice")]
pub struct SriRegistry(eqinvoice::SriRegistry);

#[pymethods]
impl SriRegistry {
    #[new]
    #[pyo3(signature = (timeout=30.0, host=None))]
    fn new(timeout: f64, host: Option<&str>) -> PyResult<Self> {
        let timeout = wait(timeout)?;
        Ok(Self(match host {
            Some(host) => eqinvoice::SriRegistry::at(host, timeout),
            None => eqinvoice::SriRegistry::new(timeout),
        }))
    }

    /// The taxpayer with that RUC; None if nobody holds it.
    fn find(&self, py: Python<'_>, ruc: &str) -> PyResult<Held<Option<Taxpayer>>> {
        py.detach(|| self.0.find(ruc)).raise(py).map(Held)
    }
}

/// A registry that holds the taxpayers it is given.
#[pyclass(frozen, module = "eqinvoice")]
pub struct SimulatedRegistry(eqinvoice::SimulatedRegistry);

#[pymethods]
impl SimulatedRegistry {
    #[new]
    #[pyo3(signature = (*taxpayers))]
    fn new(taxpayers: &Bound<'_, PyTuple>) -> PyResult<Self> {
        let held = Vec::<Taxpayer>::from_python(taxpayers.as_any())?;
        Ok(Self(eqinvoice::SimulatedRegistry::new(held)))
    }

    fn find(&self, py: Python<'_>, ruc: &str) -> PyResult<Held<Option<Taxpayer>>> {
        self.0.find(ruc).raise(py).map(Held)
    }
}
