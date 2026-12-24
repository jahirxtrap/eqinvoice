use std::path::PathBuf;
use std::time::Duration;

use eqinvoice::TIMEOUT;
use eqinvoice::pdf::{
    self, Authority, Identification, IdentificationKind, Integrity, LaterChange, PdfPreview,
    PdfSignature, Placement, SignatureRequest, Signer, StampWords, Timestamped,
};
use jiff::{Timestamp, ZonedDateTime};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use crate::bridge::Held;
use crate::classes::{Definition, bridge_codes, enumerations, record};
use crate::errors::Raise;
use crate::functions::Credential;

type Text = String;

bridge_codes! {
    Authority as "Authority",
    IdentificationKind as "IdentificationKind",
    Integrity as "Integrity",
    LaterChange as "LaterChange",
}

record! {
    #[doc = "A document or number a certificate identifies its signer by, or their company."]
    Identification as "Identification" {
        kind: IdentificationKind,
        country: Option<Text>,
        number: Text,
    }
}

record! {
    #[doc = "Whose a certificate is, from any authority of any country."]
    Signer as "Signer" {
        name: Text,
        identifications: Vec<Identification>,
        subject_serial: Option<Text>,
        organization: Option<Text>,
        issuer: Text,
        serial: Text,
        valid_from: Timestamp,
        valid_until: Timestamp,
    }
}

record! {
    #[doc = "The words a stamp is written with."]
    StampWords as "StampWords" {
        signed_by: Text,
        issuer: Text,
        reason: Text,
        location: Text,
        preview: Text,
    }
}

record! {
    #[doc = "How a PDF is to be signed; as it is, the stamp goes at the end of the last page."]
    SignatureRequest as "SignatureRequest" {
        visible: bool = true,
        page: Option<u64> = None,
        x_mm: Option<f64> = None,
        y_mm: Option<f64> = None,
        width_mm: Option<f64> = None,
        qr: bool = true,
        language: Text = SignatureRequest::default().language,
        words: Option<StampWords> = None,
        reason: Option<Text> = None,
        location: Option<Text> = None,
        field: Option<Text> = None,
        font: Option<PathBuf> = None,
    }
}

record! {
    #[doc = "Where a stamp goes, in millimetres from its page's top left corner as it is seen."]
    Placement as "Placement" {
        page: u64,
        x_mm: f64,
        y_mm: f64,
        width_mm: f64,
        height_mm: f64,
    }
}

record! {
    #[doc = "How a document will look once signed, to be approved: a PDF nobody has signed yet."]
    PdfPreview as "PdfPreview" {
        document: Vec<u8>,
        signer: Signer,
        placement: Option<Placement>,
        pages: u64,
        field: Text,
        open_fields: Vec<Text>,
        signatures: u64,
    }
}

record! {
    #[doc = "When an authority of timestamps says a signature already existed."]
    Timestamped as "Timestamped" { at: Timestamp, signer: Signer, authority: Authority }
}

record! {
    #[doc = "One signature of a PDF: whose, when, and whether the document is what they signed."]
    PdfSignature as "PdfSignature" {
        field: Text,
        integrity: Integrity,
        detail: Option<Text>,
        signer: Option<Signer>,
        authority: Authority,
        in_force: bool,
        signed_at: Option<Timestamp>,
        timestamp: Option<Timestamped>,
        reason: Option<Text>,
        location: Option<Text>,
        algorithm: Option<Text>,
        covers_document: bool,
        later_changes: Vec<LaterChange>,
    }
}

/// A timestamping authority (RFC 3161); its address carries its user and password if it has any.
#[pyclass(frozen, eq, module = "eqinvoice.pdf")]
#[derive(PartialEq)]
pub struct TimestampAuthority(pdf::TimestampAuthority);

#[pymethods]
impl TimestampAuthority {
    #[new]
    #[pyo3(signature = (address, timeout=TIMEOUT.as_secs_f64()))]
    fn new(py: Python<'_>, address: &str, timeout: f64) -> PyResult<Self> {
        let timeout = Duration::try_from_secs_f64(timeout).unwrap_or(TIMEOUT);
        pdf::TimestampAuthority::with_timeout(address, timeout).raise(py).map(Self)
    }
}

/// How a PDF will look once signed, and where the stamp goes; it signs nothing.
#[pyfunction]
#[pyo3(signature = (document, request, credential, at, password=None))]
pub fn preview(
    py: Python<'_>,
    document: Vec<u8>,
    request: Held<SignatureRequest>,
    credential: PyRef<'_, Credential>,
    at: Held<ZonedDateTime>,
    password: Option<&str>,
) -> PyResult<Held<PdfPreview>> {
    let held = &credential.0;
    py.detach(|| pdf::preview(&document, &request.0, held, &at.0, password)).raise(py).map(Held)
}

/// Whether a PDF is a preview of one to sign.
#[pyfunction]
pub fn is_preview(document: Vec<u8>) -> bool {
    pdf::is_preview(&document)
}

/// The original of a preview signed as the preview shows, once it proves to be that preview.
#[pyfunction]
#[pyo3(signature = (preview, credential, at, password=None, timestamps=None))]
pub fn sign_preview<'py>(
    py: Python<'py>,
    preview: Vec<u8>,
    credential: PyRef<'py, Credential>,
    at: Held<ZonedDateTime>,
    password: Option<&str>,
    timestamps: Option<PyRef<'py, TimestampAuthority>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let held = &credential.0;
    let authority = timestamps.as_ref().map(|authority| &authority.0);
    let signed = py.detach(|| pdf::sign_preview(&preview, held, &at.0, password, authority));
    Ok(PyBytes::new(py, &signed.raise(py)?))
}

/// A PDF signed with a PAdES signature, its own bytes and earlier signatures untouched.
#[pyfunction]
#[pyo3(signature = (document, request, credential, at, password=None, timestamps=None))]
pub fn sign<'py>(
    py: Python<'py>,
    document: Vec<u8>,
    request: Held<SignatureRequest>,
    credential: PyRef<'py, Credential>,
    at: Held<ZonedDateTime>,
    password: Option<&str>,
    timestamps: Option<PyRef<'py, TimestampAuthority>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let held = &credential.0;
    let authority = timestamps.as_ref().map(|authority| &authority.0);
    let signed = py.detach(|| pdf::sign(&document, &request.0, held, &at.0, password, authority));
    Ok(PyBytes::new(py, &signed.raise(py)?))
}

/// Every signature of a PDF, judged without asking anyone; trusted holds certificates.
#[pyfunction]
#[pyo3(signature = (document, password=None, trusted=Vec::new()))]
pub fn verify(
    py: Python<'_>,
    document: Vec<u8>,
    password: Option<&str>,
    trusted: Vec<Vec<u8>>,
) -> PyResult<Held<Vec<PdfSignature>>> {
    py.detach(|| pdf::verify(&document, password, &trusted)).raise(py).map(Held)
}

/// The languages a stamp's words come in, by their ISO 639-1 codes.
#[pyfunction]
pub fn stamp_languages() -> Vec<&'static str> {
    pdf::stamp_languages()
}

/// A stamp's words in a language, whatever region its code adds.
#[pyfunction]
pub fn stamp_words(py: Python<'_>, language: &str) -> PyResult<Held<StampWords>> {
    pdf::stamp_words(language).raise(py).map(Held)
}

pub fn define_pdf(module: &Bound<'_, PyModule>) -> PyResult<()> {
    enumerations!(module, Authority, IdentificationKind, Integrity, LaterChange);
    let plain = || Definition::new(module);
    plain().record::<Identification>()?;
    plain().record::<Signer>()?;
    plain().record::<StampWords>()?;
    plain().record::<SignatureRequest>()?;
    plain().record::<Placement>()?;
    plain().record::<PdfPreview>()?;
    plain().record::<Timestamped>()?;
    plain().record::<PdfSignature>()?;
    module.add_class::<TimestampAuthority>()?;
    module.add_function(wrap_pyfunction!(is_preview, module)?)?;
    module.add_function(wrap_pyfunction!(preview, module)?)?;
    module.add_function(wrap_pyfunction!(sign, module)?)?;
    module.add_function(wrap_pyfunction!(sign_preview, module)?)?;
    module.add_function(wrap_pyfunction!(stamp_languages, module)?)?;
    module.add_function(wrap_pyfunction!(stamp_words, module)?)?;
    module.add_function(wrap_pyfunction!(verify, module)?)
}
