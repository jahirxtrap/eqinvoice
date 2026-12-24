mod bridge;
mod classes;
mod errors;
mod functions;
mod pdf;
mod records;
mod ride;
mod services;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyList;

use classes::{PACKAGE, protocol};

const PDF: &str = "eqinvoice.pdf";
const RIDE: &str = "eqinvoice.ride";

/// The public names of a module, in order.
fn publish(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let mut names: Vec<String> = module.dict().keys().extract()?;
    names.retain(|name| !name.starts_with('_'));
    names.sort_unstable();
    module.setattr("__all__", PyList::new(module.py(), names)?)
}

fn ride_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, RIDE)?;
    records::define_ride_records(&module)?;
    module.add_function(wrap_pyfunction!(ride::default_labels, &module)?)?;
    module.add_function(wrap_pyfunction!(ride::read_labels, &module)?)?;
    module.add_function(wrap_pyfunction!(ride::render, &module)?)?;
    publish(&module)?;
    Ok(module)
}

fn pdf_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, PDF)?;
    pdf::define_pdf(&module)?;
    publish(&module)?;
    Ok(module)
}

/// Serves the MCP server over stdio until its client leaves.
#[pyfunction]
#[pyo3(name = "_serve")]
fn serve(py: Python<'_>) -> PyResult<()> {
    let signal = py.import("signal")?;
    signal.call_method1("signal", (signal.getattr("SIGINT")?, signal.getattr("SIG_DFL")?))?;
    py.detach(eqinvoice_mcp::serve).map_err(|broken| PyRuntimeError::new_err(broken.to_string()))
}

macro_rules! functions {
    ($module:expr, $($function:ident),+ $(,)?) => {
        $($module.add_function(wrap_pyfunction!(functions::$function, $module)?)?;)+
    };
}

/// Every electronic voucher of Ecuador's SRI: build, sign, send, authorize, read and print.
#[pymodule(name = "eqinvoice")]
fn library(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.setattr("__name__", PACKAGE)?;
    records::define_records(module)?;
    errors::define_errors(module)?;
    protocol(module, "Sri", "The SRI's two services: send(document) and authorize(access_key).")?;
    protocol(module, "BatchSri", "An Sri that also answers authorize_batch(access_key).")?;
    protocol(module, "Registry", "Where a RUC is looked up: find(ruc), None if nobody holds it.")?;
    functions!(
        module,
        access_key,
        batch,
        build,
        cents,
        check_digit,
        details,
        issue_date,
        issued_between,
        issued_to,
        issuer_legend,
        load_credential,
        period_sales,
        price_line,
        read,
        read_credential,
        read_voucher,
        rimpe_legend,
        sign,
        sign_voucher,
        simulated_credential,
        tax_on,
        usable,
        validate,
        voucher_number,
        withhold,
    );
    module.add_function(wrap_pyfunction!(serve, module)?)?;
    module.add_class::<functions::Credential>()?;
    module.add_class::<services::SimulatedRegistry>()?;
    module.add_class::<services::SimulatedSri>()?;
    module.add_class::<services::SriRegistry>()?;
    module.add_class::<services::SriWebServices>()?;
    publish(module)?;
    let modules = py.import("sys")?.getattr("modules")?;
    modules.set_item(PDF, pdf_module(py)?)?;
    modules.set_item(RIDE, ride_module(py)?)
}
