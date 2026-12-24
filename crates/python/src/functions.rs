use std::path::PathBuf;

use eqinvoice::{
    AnyVoucher, Decimal, Environment, Issued, Issuer, Line, PeriodSales, Retention, RetentionTax,
    SIMULATED_SUBJECT, SignatureDetails, TaxGroup, VoucherKind,
};
use jiff::Timestamp;
use jiff::civil::Date;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyTuple};

use crate::bridge::{Bridge, Held};
use crate::errors::Raise;

/// A signature that can sign: its key and the certificate that says whose it is.
#[pyclass(frozen, eq, module = "eqinvoice")]
#[derive(PartialEq)]
pub struct Credential(pub eqinvoice::Credential);

#[pymethods]
impl Credential {
    /// The certificate, in DER.
    #[getter]
    fn certificate<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, self.0.certificate())
    }

    fn __repr__(&self) -> String {
        let held = self.0.details();
        format!("Credential(subject='{}', serial='{}')", held.subject, held.serial)
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.0.certificate().hash(&mut hasher);
        hasher.finish()
    }
}

/// The clave de acceso, with a fresh numeric code and its check digit.
#[pyfunction]
#[expect(clippy::too_many_arguments)]
pub fn access_key(
    py: Python<'_>,
    issued_on: Held<Date>,
    kind: Held<VoucherKind>,
    ruc: &str,
    environment: Held<Environment>,
    establishment: &str,
    point: &str,
    sequential: u64,
) -> PyResult<String> {
    eqinvoice::access_key(issued_on.0, kind.0, ruc, environment.0, establishment, point, sequential)
        .raise(py)
}

/// The SRI's modulo 11 digit over a run of digits.
#[pyfunction]
pub fn check_digit(py: Python<'_>, digits: &str) -> PyResult<String> {
    eqinvoice::check_digit(digits).raise(py)
}

/// The day it is on the SRI's clock.
#[pyfunction]
pub fn issue_date(now: Held<Timestamp>) -> Held<Date> {
    Held(eqinvoice::issue_date(now.0))
}

/// A voucher's number as the SRI prints it, such as 001-002-000000015.
#[pyfunction]
pub fn voucher_number(establishment: &str, point: &str, sequential: u64) -> String {
    eqinvoice::voucher_number(establishment, point, sequential)
}

/// The voucher as the SRI's unsigned XML.
#[pyfunction]
pub fn build<'py>(
    py: Python<'py>,
    voucher: Held<AnyVoucher>,
    issuer: Held<Issuer>,
) -> PyResult<Bound<'py, PyBytes>> {
    let document = eqinvoice::build(&voucher.0, &issuer.0).raise(py)?;
    Ok(PyBytes::new(py, &document))
}

/// The regime's legend an issuer carries, if any.
#[pyfunction]
pub fn issuer_legend(issuer: Held<Issuer>) -> Option<&'static str> {
    eqinvoice::issuer_legend(&issuer.0)
}

/// The legend the SRI asks a RIMPE taxpayer to carry.
#[pyfunction]
pub fn rimpe_legend() -> &'static str {
    eqinvoice::rimpe_legend()
}

/// The document checked against the SRI's schema, refused with every reason it gives.
#[pyfunction]
pub fn validate(py: Python<'_>, kind: Held<VoucherKind>, document: Vec<u8>) -> PyResult<()> {
    py.detach(|| eqinvoice::validate(kind.0, &document)).raise(py)
}

/// The amount to the cent, halves rounded away from zero.
#[pyfunction]
pub fn cents(amount: Held<Decimal>) -> Held<Decimal> {
    Held(eqinvoice::cents(amount.0))
}

/// A line with its subtotal and its IVA worked out to the cent.
#[pyfunction]
#[pyo3(signature = (code, description, quantity, unit_price, rate_code, discount=Held(Decimal::ZERO)))]
pub fn price_line(
    py: Python<'_>,
    code: &str,
    description: &str,
    quantity: Held<Decimal>,
    unit_price: Held<Decimal>,
    rate_code: &str,
    discount: Held<Decimal>,
) -> PyResult<Held<Line>> {
    eqinvoice::price_line(code, description, quantity.0, unit_price.0, rate_code, discount.0)
        .raise(py)
        .map(Held)
}

/// A base with the IVA of its rate, to the cent.
#[pyfunction]
pub fn tax_on(py: Python<'_>, base: Held<Decimal>, rate_code: &str) -> PyResult<Held<TaxGroup>> {
    eqinvoice::tax_on(base.0, rate_code).raise(py).map(Held)
}

/// An IVA retention takes its percentage from the SRI's code; income and ISD bring theirs.
#[pyfunction]
#[pyo3(signature = (tax, code, base, percentage=None))]
pub fn withhold(
    py: Python<'_>,
    tax: Held<RetentionTax>,
    code: &str,
    base: Held<Decimal>,
    percentage: Option<Held<Decimal>>,
) -> PyResult<Held<Retention>> {
    eqinvoice::withhold(tax.0, code, base.0, percentage.map(|held| held.0)).raise(py).map(Held)
}

/// The vouchers issued from one day to the other, both included.
#[pyfunction]
pub fn issued_between<'py>(
    vouchers: &Bound<'py, PyAny>,
    since: Held<Date>,
    until: Held<Date>,
) -> PyResult<Bound<'py, PyTuple>> {
    let py = vouchers.py();
    eqinvoice::issued_between([], since.0, until.0).raise(py)?;
    let mut held = Vec::new();
    for voucher in vouchers.try_iter()? {
        let voucher = voucher?;
        if (since.0..=until.0).contains(&Date::from_python(&voucher.getattr("issued_on")?)?) {
            held.push(voucher);
        }
    }
    PyTuple::new(py, held)
}

/// Invoices and debit notes add up, credit notes offset them; other kinds are no sales.
#[pyfunction]
pub fn period_sales(
    py: Python<'_>,
    vouchers: Held<Vec<AnyVoucher>>,
    since: Held<Date>,
    until: Held<Date>,
) -> PyResult<Held<PeriodSales>> {
    eqinvoice::period_sales(&vouchers.0, since.0, until.0).raise(py).map(Held)
}

/// The voucher an authorization record holds, as the SRI authorized it.
#[pyfunction]
pub fn read(py: Python<'_>, record: &str) -> PyResult<Held<Issued>> {
    eqinvoice::read(record).raise(py).map(Held)
}

/// The voucher a signed or unsigned document carries.
#[pyfunction]
pub fn read_voucher(py: Python<'_>, document: Vec<u8>) -> PyResult<Held<AnyVoucher>> {
    eqinvoice::read_voucher(&document).raise(py).map(Held)
}

/// Signed vouchers in one lote under its own access key, sent like a voucher.
#[pyfunction]
pub fn batch<'py>(
    py: Python<'py>,
    documents: Vec<Vec<u8>>,
    ruc: &str,
    access_key: &str,
) -> PyResult<Bound<'py, PyBytes>> {
    let lote = eqinvoice::batch(&documents, ruc, access_key).raise(py)?;
    Ok(PyBytes::new(py, &lote))
}

/// The .p12's keys whose certificates sign, past any key that only enciphers.
#[pyfunction]
pub fn load_credential(py: Python<'_>, data: Vec<u8>, password: &str) -> PyResult<Credential> {
    py.detach(|| eqinvoice::load_credential(&data, password)).raise(py).map(Credential)
}

/// The signature a .p12 file holds.
#[pyfunction]
pub fn read_credential(py: Python<'_>, path: PathBuf, password: &str) -> PyResult<Credential> {
    py.detach(|| eqinvoice::read_credential(&path, password)).raise(py).map(Credential)
}

/// A self-signed signature for development and tests; the SRI itself would refuse it.
#[pyfunction]
#[pyo3(signature = (subject=SIMULATED_SUBJECT))]
pub fn simulated_credential(py: Python<'_>, subject: &str) -> PyResult<Credential> {
    py.detach(|| eqinvoice::simulated_credential(subject)).raise(py).map(Credential)
}

/// The signature as a person reads it, whether or not it is still valid.
#[pyfunction]
pub fn details(credential: PyRef<'_, Credential>) -> Held<SignatureDetails> {
    Held(credential.0.details().clone())
}

/// The signature, refused outside the days its certificate is valid.
#[pyfunction]
pub fn usable<'py>(
    credential: Bound<'py, Credential>,
    now: Held<Timestamp>,
) -> PyResult<Bound<'py, Credential>> {
    eqinvoice::usable(&credential.get().0, now.0).raise(credential.py())?;
    Ok(credential)
}

/// Refused if it signs no vouchers or names other RUCs; naming none, the SRI judges it.
#[pyfunction]
pub fn issued_to<'py>(
    credential: Bound<'py, Credential>,
    ruc: &str,
) -> PyResult<Bound<'py, Credential>> {
    eqinvoice::issued_to(&credential.get().0, ruc).raise(credential.py())?;
    Ok(credential)
}

/// An unsigned document signed as the SRI asks, its root being the element named comprobante.
#[pyfunction]
pub fn sign<'py>(
    py: Python<'py>,
    document: Vec<u8>,
    credential: PyRef<'py, Credential>,
    at: Held<Timestamp>,
) -> PyResult<Bound<'py, PyBytes>> {
    let held = &credential.0;
    let signed = py.detach(|| eqinvoice::sign(&document, held, at.0)).raise(py)?;
    Ok(PyBytes::new(py, &signed))
}

/// The voucher built, signed and checked against the SRI's schema, ready to send.
#[pyfunction]
pub fn sign_voucher<'py>(
    py: Python<'py>,
    voucher: Held<AnyVoucher>,
    issuer: Held<Issuer>,
    credential: PyRef<'py, Credential>,
    now: Held<Timestamp>,
) -> PyResult<Bound<'py, PyBytes>> {
    let held = &credential.0;
    let signed =
        py.detach(|| eqinvoice::sign_voucher(&voucher.0, &issuer.0, held, now.0)).raise(py)?;
    Ok(PyBytes::new(py, &signed))
}
