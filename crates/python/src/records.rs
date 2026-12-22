use std::path::PathBuf;

use eqinvoice::ride::{ImageLogo, Layout, MarkLogo, NAME_GAP, NAME_SIZE};
use eqinvoice::{
    Abroad, AnyVoucher, Authorization, Buyer, BuyerKind, CredentialProblem, Decimal, Environment,
    Establishment, GuideItem, Issued, Issuer, Line, Message, Modified, Numbered, Payment,
    PaymentForm, PeriodSales, RateSales, Reception, Recipient, Reference, RemissionGuide,
    Retention, RetentionTax, SignatureDetails, SubjectType, SupportDocument, TaxGroup, Taxpayer,
    Voucher, VoucherKind, Withholding,
};
use jiff::civil::Date;
use jiff::{Timestamp, ZonedDateTime};
use pyo3::prelude::*;
use pyo3::wrap_pyfunction;

use crate::bridge::{Bridge, Held, unexpected};
use crate::classes::{
    Definition, Record, bridge_codes, class, define, enumerations, record, typed,
};
use crate::errors::raised;

type Text = String;
type Texts = Vec<(String, String)>;

bridge_codes! {
    VoucherKind as "VoucherKind",
    Environment as "Environment",
    BuyerKind as "BuyerKind",
    RetentionTax as "RetentionTax",
    SubjectType as "SubjectType",
    PaymentForm as "PaymentForm",
    CredentialProblem as "CredentialProblem",
    Layout as "Layout",
}

record! {
    Issuer as "Issuer" {
        legal_name: Text,
        ruc: Text,
        head_office_address: Text,
        keeps_accounts: bool,
        trade_name: Option<Text> = None,
        special_taxpayer: Option<Text> = None,
        withholding_agent: Option<Text> = None,
        rimpe: bool = false,
        system_provider_ruc: Option<Text> = None,
        popular_business: bool = false,
    }
}

record! {
    #[doc = "The other party: the buyer, a settlement's supplier, a guide's carrier or the withheld."]
    Buyer as "Buyer" {
        kind: BuyerKind,
        identification: Option<Text> = None,
        name: Option<Text> = None,
        email: Option<Text> = None,
        address: Option<Text> = None,
    }
}

record! {
    #[doc = "One line, already split: every amount before IVA, then the IVA itself."]
    Line as "Line" {
        code: Text,
        description: Text,
        quantity: Decimal,
        unit_price: Decimal,
        discount: Decimal,
        subtotal: Decimal,
        vat: Decimal,
        rate_code: Text,
        rate_percentage: Decimal,
    }
}

record! {
    #[doc = "Part of what an invoice was paid with: the SRI's payment form and the amount."]
    Payment as "Payment" { form: PaymentForm, amount: Decimal }
}

record! {
    Modified as "Modified" { number: Text, issued_on: Date, reason: Text }
}

record! {
    TaxGroup as "TaxGroup" { code: Text, base: Decimal, vat: Decimal, rate: Decimal }
}

record! {
    Numbered as "Numbered" {
        kind: VoucherKind,
        environment: Environment,
        access_key: Text,
        establishment: Text,
        point: Text,
        sequential: u64,
        establishment_address: Text,
        issued_on: Date,
    }
}

record! {
    #[doc = "The priced kinds; a debit note's lines are its charges."]
    Voucher as "Voucher", inside numbered: Numbered {
        buyer: Buyer,
        lines: Vec<Line>,
        payments: Vec<Payment> = Vec::new(),
        modified: Option<Modified> = None,
        extra: Texts = Vec::new(),
    }
}

record! {
    GuideItem as "GuideItem" {
        description: Text,
        quantity: Decimal,
        code: Option<Text> = None,
        extra_code: Option<Text> = None,
        details: Texts = Vec::new(),
    }
}

record! {
    #[doc = "A document named by its SRI type code, such as 01 for an invoice, and its number."]
    Reference as "Reference" {
        document_code: Text,
        number: Text,
        issued_on: Date,
        authorization: Option<Text> = None,
    }
}

record! {
    Recipient as "Recipient" {
        identification: Text,
        name: Text,
        address: Text,
        reason: Text,
        items: Vec<GuideItem>,
        route: Option<Text> = None,
        destination: Option<Text> = None,
        customs_document: Option<Text> = None,
        supporting: Option<Reference> = None,
    }
}

record! {
    RemissionGuide as "RemissionGuide", inside numbered: Numbered {
        carrier: Buyer,
        plate: Text,
        departure: Text,
        starts_on: Date,
        ends_on: Date,
        recipients: Vec<Recipient>,
        extra: Texts = Vec::new(),
    }
}

record! {
    Retention as "Retention" {
        tax: RetentionTax,
        code: Text,
        base: Decimal,
        percentage: Decimal,
        withheld: Decimal,
    }
}

record! {
    #[doc = "A payment abroad, by the ATS catalog's regime and country codes."]
    Abroad as "Abroad" {
        regime: Text,
        country: Text,
        double_taxation: bool,
        withheld_by_law: bool,
        preferential: bool,
    }
}

record! {
    #[doc = "The purchase a withholding stands on; support_code is the ATS catalog's."]
    SupportDocument as "SupportDocument" {
        support_code: Text,
        document: Reference,
        taxes: Vec<TaxGroup>,
        retentions: Vec<Retention>,
        payments: Vec<Payment>,
        registered_on: Option<Date> = None,
        abroad: Option<Abroad> = None,
    }
}

record! {
    Withholding as "Withholding", inside numbered: Numbered {
        subject: Buyer,
        fiscal_period: Date,
        documents: Vec<SupportDocument>,
        related_party: bool = false,
        subject_type: Option<SubjectType> = None,
        extra: Texts = Vec::new(),
    }
}

record! {
    #[doc = "A voucher as the SRI authorized it."]
    Issued as "Issued" {
        voucher: AnyVoucher,
        issuer: Issuer,
        authorized_at: ZonedDateTime,
        authorization_number: Text,
        total: Decimal,
        ice: Decimal = Decimal::ZERO,
        irbpnr: Decimal = Decimal::ZERO,
        tip: Option<Decimal> = None,
    }
}

record! {
    Message as "Message" { identifier: Text, text: Text, detail: Text, kind: Text }
}

record! {
    #[doc = "What the reception service answered to a signed document."]
    Reception as "Reception" { received: bool, messages: Vec<Message> }
}

record! {
    #[doc = "How the SRI authorized a voucher or why it did not, with its record as it answered it."]
    Authorization as "Authorization" {
        authorized: bool,
        authorized_at: Option<ZonedDateTime>,
        record: Text,
        messages: Vec<Message>,
    }
}

record! {
    Establishment as "Establishment" {
        number: Text,
        address: Text,
        trade_name: Option<Text>,
        head_office: bool,
        open: bool,
    }
}

record! {
    Taxpayer as "Taxpayer" {
        ruc: Text,
        legal_name: Text,
        active: bool,
        regime: Text,
        keeps_accounts: bool,
        withholding_agent: bool,
        special_taxpayer: bool,
        activity: Text,
        establishments: Vec<Establishment>,
        category: Text = String::new(),
    }
}

record! {
    RateSales as "RateSales" {
        code: Text,
        rate: Decimal,
        gross: Decimal,
        net: Decimal,
        vat: Decimal,
    }
}

record! {
    PeriodSales as "PeriodSales" {
        since: Date,
        until: Date,
        invoices: u64,
        credit_notes: u64,
        rates: Vec<RateSales>,
        vat: Decimal,
        debit_notes: u64 = 0,
    }
}

record! {
    SignatureDetails as "SignatureDetails" {
        subject: Text,
        issuer: Text,
        serial: Text,
        valid_from: Timestamp,
        valid_until: Timestamp,
        rucs: Vec<Text> = Vec::new(),
    }
}

record! {
    #[doc = "A picture, and optionally its version for one ink."]
    ImageLogo as "ImageLogo" { path: PathBuf, one_ink_path: Option<PathBuf> = None }
}

record! {
    #[doc = "A mark of straight shapes and a name in its own typeface, both read from SVG files."]
    MarkLogo as "MarkLogo" {
        mark: PathBuf,
        name: PathBuf,
        font: PathBuf,
        name_size: f64 = NAME_SIZE,
        gap: f64 = NAME_GAP,
    }
}

impl Bridge for AnyVoucher {
    fn annotation() -> String {
        "AnyVoucher".to_owned()
    }

    fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Self::Voucher(held) => held.to_python(py),
            Self::RemissionGuide(held) => held.to_python(py),
            Self::Withholding(held) => held.to_python(py),
        }
    }

    fn from_python(held: &Bound<'_, PyAny>) -> PyResult<Self> {
        let is = |name| held.is_instance(&class(held.py(), name)?);
        if is(Voucher::NAME)? {
            Voucher::from_python(held).map(Self::from)
        } else if is(RemissionGuide::NAME)? {
            RemissionGuide::from_python(held).map(Self::from)
        } else if is(Withholding::NAME)? {
            Withholding::from_python(held).map(Self::from)
        } else {
            Err(unexpected(held, "Voucher, RemissionGuide or Withholding"))
        }
    }
}

#[pyfunction]
#[pyo3(text_signature = "(self, number)")]
fn establishment(taxpayer: Held<Taxpayer>, number: &str) -> Held<Option<Establishment>> {
    Held(taxpayer.0.establishment(number).cloned())
}

/// The issuer its vouchers name; only an agent or special taxpayer brings its number.
#[pyfunction]
#[pyo3(
    signature = (
        taxpayer, trade_name=None, withholding_agent=None, special_taxpayer=None,
        system_provider_ruc=None
    ),
    text_signature = "(self, trade_name=None, withholding_agent=None, special_taxpayer=None, \
                      system_provider_ruc=None)"
)]
fn issuer(
    py: Python<'_>,
    taxpayer: Held<Taxpayer>,
    trade_name: Option<String>,
    withholding_agent: Option<String>,
    special_taxpayer: Option<String>,
    system_provider_ruc: Option<String>,
) -> PyResult<Held<Issuer>> {
    let details = eqinvoice::IssuerDetails {
        trade_name,
        withholding_agent,
        special_taxpayer,
        system_provider_ruc,
    };
    taxpayer.0.issuer(details).map(Held).map_err(|refused| raised(py, refused))
}

pub fn define_records(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let plain = || Definition::new(module);
    enumerations!(
        module,
        VoucherKind,
        Environment,
        BuyerKind,
        RetentionTax,
        SubjectType,
        PaymentForm,
        CredentialProblem,
    );
    plain().record::<Issuer>()?;
    plain().record::<Buyer>()?;
    plain().record::<Line>()?;
    plain().record::<Payment>()?;
    plain().record::<Modified>()?;
    plain().record::<TaxGroup>()?;
    plain().property(c"number", Numbered::number)?.record::<Numbered>()?;
    plain()
        .property(c"subtotal", Voucher::subtotal)?
        .property(c"discount", Voucher::discount)?
        .property(c"vat", Voucher::vat)?
        .property(c"total", Voucher::total)?
        .property(c"tax_groups", Voucher::tax_groups)?
        .property(c"payment_forms", Voucher::payment_forms)?
        .property(c"party", |held: &Voucher| held.buyer.clone())?
        .record::<Voucher>()?;
    plain().record::<GuideItem>()?;
    plain().record::<Reference>()?;
    plain().record::<Recipient>()?;
    plain()
        .property(c"party", |held: &RemissionGuide| held.carrier.clone())?
        .record::<RemissionGuide>()?;
    plain().record::<Retention>()?;
    plain().record::<Abroad>()?;
    plain()
        .property(c"subtotal", SupportDocument::subtotal)?
        .property(c"total", SupportDocument::total)?
        .property(c"withheld", SupportDocument::withheld)?
        .property(c"payment_forms", SupportDocument::payment_forms)?
        .record::<SupportDocument>()?;
    plain()
        .property(c"withheld", Withholding::withheld)?
        .property(c"party", |held: &Withholding| held.subject.clone())?
        .record::<Withholding>()?;
    let kinds = [Voucher::NAME, RemissionGuide::NAME, Withholding::NAME];
    define(module, "AnyVoucher", &union(module.py(), &kinds)?)?;
    plain().record::<Issued>()?;
    plain().record::<Message>()?;
    plain()
        .property(c"already_there", Reception::already_there)?
        .property(c"number_taken", Reception::number_taken)?
        .record::<Reception>()?;
    plain().record::<Authorization>()?;
    plain().record::<Establishment>()?;
    plain()
        .property(c"head_office", |held: &Taxpayer| held.head_office().cloned())?
        .method("establishment", wrap_pyfunction!(establishment, module)?)?
        .method("issuer", wrap_pyfunction!(issuer, module)?)?
        .record::<Taxpayer>()?;
    plain().record::<RateSales>()?;
    plain().record::<PeriodSales>()?;
    plain().record::<SignatureDetails>()
}

/// The type of whatever is one of those classes.
fn union<'py>(py: Python<'py>, names: &[&str]) -> PyResult<Bound<'py, PyAny>> {
    let either = py.import("operator")?.getattr("or_")?;
    let mut held = class(py, names[0])?;
    for name in &names[1..] {
        held = either.call1((held, class(py, name)?))?;
    }
    Ok(held)
}

pub fn define_ride_records(module: &Bound<'_, PyModule>) -> PyResult<()> {
    enumerations!(module, Layout);
    Definition::new(module).record::<ImageLogo>()?;
    Definition::new(module).record::<MarkLogo>()?;
    let py = module.py();
    define(module, "Labels", &typed(py, "dict[str, Any]")?)?;
    define(module, "Logo", &union(py, &[ImageLogo::NAME, MarkLogo::NAME])?)
}
