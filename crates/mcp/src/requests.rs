use std::path::PathBuf;
use std::str::FromStr;
use std::sync::LazyLock;

use eqinvoice::pdf::{SignatureRequest, StampWords, stamp_languages};
use eqinvoice::ride::default_labels;
use eqinvoice::shapes::Day;
use eqinvoice::{
    Abroad, Decimal, Environment, GuideItem, Line, MOST_EXTRA_CHARACTERS, MOST_EXTRA_FIELDS,
    Payment, PaymentForm, Recipient, Reference, RetentionTax, SubjectType, SupportDocument,
    VAT_RATES, VAT_RETENTION_RATES, VoucherKind, admitted, price_line, tax_on, withhold,
};
use jiff::civil::Date;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::desk::Desk;
use crate::errors::Result;
use crate::model::Extra;

fn choices<'a>(named: impl Iterator<Item = (&'a str, String)>) -> String {
    named.map(|(code, name)| format!("{code} = {name}")).collect::<Vec<_>>().join("; ")
}

static VAT_CODE: LazyLock<String> = LazyLock::new(|| {
    let unrated = &default_labels().subtotal_unrated;
    let named = VAT_RATES.iter().map(|(code, rate)| {
        (*code, unrated.get(*code).cloned().unwrap_or_else(|| format!("{rate}%")))
    });
    format!("The SRI's IVA rate code: {}", choices(named))
});
static PAYMENT_CODE: LazyLock<String> = LazyLock::new(|| {
    let forms = default_labels().payment_forms.iter();
    let named = forms.map(|(code, name)| (code.as_str(), name.clone()));
    format!("The SRI's payment form code: {}", choices(named))
});
static RETENTION_CODE: LazyLock<String> = LazyLock::new(|| {
    let named = VAT_RETENTION_RATES.iter().map(|(code, rate)| (*code, format!("{rate}%")));
    format!(
        "The SRI's retention code: the ATS catalog's for income tax and ISD; for IVA {}",
        choices(named)
    )
});

static EXTRA: LazyLock<String> = LazyLock::new(|| {
    format!(
        "What else this voucher says in its additional information, such as an order number; one \
         named as a field the book keeps takes its place. The SRI takes {MOST_EXTRA_FIELDS} in \
         all, of {MOST_EXTRA_CHARACTERS} characters each"
    )
});

static LANGUAGE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "The language of the stamp's words, best the document's own: {}",
        stamp_languages().join(", ")
    )
});

/// An amount given as a JSON number or as text, kept as it was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Amount(pub Decimal);

impl<'de> Deserialize<'de> for Amount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let given = Value::deserialize(deserializer)?;
        let written = match &given {
            Value::String(text) => text.trim().to_owned(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        };
        let read = Decimal::from_str(&written)
            .or_else(|_| Decimal::from_scientific(&written))
            .map_err(|_| serde::de::Error::custom(format!("{given} is no amount")))?;
        admitted(read).map(Self).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Amount {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Amount".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "anyOf": [{ "type": "number" }, { "type": "string" }] })
    }
}

fn yes() -> bool {
    true
}

fn first_point() -> String {
    "001".to_owned()
}

fn invoice_code() -> String {
    VoucherKind::Invoice.document_code().to_owned()
}

fn transfer() -> PaymentForm {
    PaymentForm::WithFinancialSystem
}

fn invoice() -> VoucherKind {
    VoucherKind::Invoice
}

/// One line as it is asked for; its subtotal and IVA are worked out to the cent.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct LineRequest {
    description: String,
    quantity: Amount,
    unit_price: Amount,
    #[schemars(description = VAT_CODE.as_str())]
    vat_rate_code: String,
    #[serde(default)]
    discount: Amount,
    #[serde(default)]
    #[schemars(description = "The line's own code; its position if absent")]
    code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ExtraRequest {
    name: String,
    value: String,
}

pub fn named(asked: Vec<ExtraRequest>) -> Extra {
    asked.into_iter().map(|field| (field.name, field.value)).collect()
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ItemRequest {
    description: String,
    quantity: Amount,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    extra_code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RecipientRequest {
    identification: String,
    name: String,
    #[schemars(description = "Where the goods arrive")]
    address: String,
    #[schemars(description = "Why they travel, such as Venta")]
    reason: String,
    items: Vec<ItemRequest>,
    #[serde(default)]
    #[schemars(description = "An authorized invoice of the book the goods were sold by")]
    invoice_number: Option<String>,
    #[serde(default)]
    route: Option<String>,
    #[serde(default)]
    #[schemars(description = "The destination establishment's code, such as 002")]
    destination: Option<String>,
    #[serde(default)]
    customs_document: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TaxRequest {
    base: Amount,
    #[schemars(description = VAT_CODE.as_str())]
    vat_rate_code: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RetentionRequest {
    #[schemars(description = "1 = income tax; 2 = IVA; 6 = ISD")]
    tax: RetentionTax,
    #[schemars(description = RETENTION_CODE.as_str())]
    code: String,
    base: Amount,
    #[serde(default)]
    #[schemars(description = "Required for income tax and ISD; IVA takes its code's")]
    percentage: Option<Amount>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SupportRequest {
    #[schemars(description = "The ATS catalog's support code, such as 01")]
    support_code: String,
    #[schemars(description = "The purchase's number: 001-001-000000001")]
    number: String,
    #[schemars(with = "Day")]
    issued_on: Date,
    taxes: Vec<TaxRequest>,
    retentions: Vec<RetentionRequest>,
    #[serde(default = "invoice_code")]
    #[schemars(description = "Its SRI type code; 01 is an invoice")]
    document_code: String,
    #[serde(default)]
    authorization: Option<String>,
    #[serde(default)]
    #[schemars(with = "Option<Day>")]
    registered_on: Option<Date>,
    #[serde(default = "transfer")]
    #[schemars(description = PAYMENT_CODE.as_str())]
    payment_form: PaymentForm,
    #[serde(default)]
    #[schemars(description = "Only for a payment abroad")]
    abroad: Option<Abroad>,
}

pub fn priced(lines: Vec<LineRequest>) -> Result<Vec<Line>> {
    let numbered = lines.into_iter().zip(1..);
    numbered
        .map(|(line, position): (_, usize)| {
            let code = line.code.filter(|code| !code.is_empty());
            Ok(price_line(
                &code.unwrap_or_else(|| position.to_string()),
                &line.description,
                line.quantity.0,
                line.unit_price.0,
                &line.vat_rate_code,
                line.discount.0,
            )?)
        })
        .collect()
}

pub fn recipients(desk: &Desk, asked: Vec<RecipientRequest>) -> Result<Vec<Recipient>> {
    let read = |asked: RecipientRequest| {
        let invoice = asked.invoice_number.filter(|number| !number.is_empty());
        let items = asked.items.into_iter().map(|item| GuideItem {
            description: item.description,
            quantity: item.quantity.0,
            code: item.code,
            extra_code: item.extra_code,
            details: Vec::new(),
        });
        Ok(Recipient {
            identification: asked.identification,
            name: asked.name,
            address: asked.address,
            reason: asked.reason,
            items: items.collect(),
            route: asked.route,
            destination: asked.destination,
            customs_document: asked.customs_document,
            supporting: invoice.map(|number| desk.reference(&number)).transpose()?,
        })
    };
    asked.into_iter().map(read).collect()
}

pub fn supports(asked: Vec<SupportRequest>) -> Result<Vec<SupportDocument>> {
    let read = |asked: SupportRequest| {
        let taxes = asked.taxes.iter().map(|tax| tax_on(tax.base.0, &tax.vat_rate_code));
        let retentions = asked.retentions.iter().map(|held| {
            withhold(held.tax, &held.code, held.base.0, held.percentage.map(|given| given.0))
        });
        let mut held = SupportDocument {
            support_code: asked.support_code,
            document: Reference {
                document_code: asked.document_code,
                number: asked.number,
                issued_on: asked.issued_on,
                authorization: asked.authorization,
            },
            taxes: taxes.collect::<eqinvoice::Result<_>>()?,
            retentions: retentions.collect::<eqinvoice::Result<_>>()?,
            payments: Vec::new(),
            registered_on: asked.registered_on,
            abroad: asked.abroad,
        };
        held.payments = vec![Payment { form: asked.payment_form, amount: held.total() }];
        Ok(held)
    };
    asked.into_iter().map(read).collect()
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(extend("properties" = {}))]
pub struct Nothing {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LookUp {
    pub ruc: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Configure {
    pub ruc: String,
    pub environment: Environment,
    #[serde(default)]
    #[schemars(description = "Its establishment's code, such as 002; the head office if absent")]
    pub establishment: Option<String>,
    #[serde(default = "first_point")]
    pub point: String,
    #[serde(default)]
    #[schemars(
        description = "Its withholding agent resolution, if the SRI's registry lists it so"
    )]
    pub withholding_agent: Option<String>,
    #[serde(default)]
    #[schemars(description = "Its special taxpayer number, if the SRI's registry lists it so")]
    pub special_taxpayer: Option<String>,
    #[serde(default)]
    #[schemars(
        description = "The RUC of whoever provides the invoicing system, for every voucher"
    )]
    pub system_provider_ruc: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Register {
    #[schemars(description = "A RUC, a cédula, a passport or a foreign tax number")]
    pub identification: String,
    #[serde(default)]
    #[schemars(description = "Where the client receives its vouchers")]
    pub email: Option<String>,
    #[serde(default)]
    #[schemars(description = "Required for anything but a RUC")]
    pub name: Option<String>,
    #[serde(default)]
    #[schemars(description = "Printed on invoices and purchase settlements")]
    pub address: Option<String>,
    #[serde(default)]
    #[schemars(description = "The identification is a foreign tax administration's")]
    pub foreign: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Forget {
    pub identification: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct KeepExtraField {
    #[schemars(description = "Its printed name, such as Teléfono; one of the same name goes")]
    pub name: String,
    pub value: String,
    #[serde(default)]
    #[schemars(
        description = "The vouchers that carry it: how to pay belongs on invoice and debit_note; \
                       every kind if absent"
    )]
    pub kinds: Vec<VoucherKind>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ForgetExtraField {
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftInvoice {
    #[schemars(description = "The identification of a client in the book")]
    pub client: String,
    pub lines: Vec<LineRequest>,
    #[serde(default = "transfer")]
    #[schemars(description = PAYMENT_CODE.as_str())]
    pub payment_form: PaymentForm,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftCreditNote {
    #[schemars(description = "An authorized invoice: 001-001-000000001")]
    pub invoice_number: String,
    pub reason: String,
    #[serde(default)]
    #[schemars(description = "What is credited; the whole invoice if absent")]
    pub lines: Option<Vec<LineRequest>>,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftDebitNote {
    #[schemars(description = "An authorized invoice: 001-001-000000001")]
    pub invoice_number: String,
    #[schemars(description = "What is charged; each description is its reason")]
    pub charges: Vec<LineRequest>,
    #[serde(default = "transfer")]
    #[schemars(description = PAYMENT_CODE.as_str())]
    pub payment_form: PaymentForm,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftPurchaseSettlement {
    #[schemars(description = "The identification of a supplier in the book")]
    pub supplier: String,
    pub lines: Vec<LineRequest>,
    #[serde(default = "transfer")]
    #[schemars(description = PAYMENT_CODE.as_str())]
    pub payment_form: PaymentForm,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftRemissionGuide {
    #[schemars(description = "The identification of a carrier in the book")]
    pub carrier: String,
    pub plate: String,
    #[schemars(description = "Where the goods leave from")]
    pub departure: String,
    #[schemars(with = "Day")]
    pub starts_on: Date,
    #[schemars(with = "Day")]
    pub ends_on: Date,
    pub recipients: Vec<RecipientRequest>,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftWithholding {
    #[schemars(description = "The identification of the withheld in the book")]
    pub subject: String,
    #[schemars(with = "Day", description = "Any day of the month withheld")]
    pub fiscal_period: Date,
    pub documents: Vec<SupportRequest>,
    #[serde(default)]
    pub related_party: bool,
    #[serde(default)]
    #[schemars(description = "For a foreign identification: 01 = person; 02 = company")]
    pub subject_type: Option<SubjectType>,
    #[serde(default)]
    #[schemars(description = EXTRA.as_str())]
    pub extra: Vec<ExtraRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ByDraft {
    pub identifier: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Check {
    #[schemars(description = "001-001-000000001")]
    pub number: String,
    #[serde(default = "invoice")]
    pub kind: VoucherKind,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Period {
    #[schemars(with = "Day", description = "The period's first day, such as 2026-11-01")]
    pub since: Date,
    #[schemars(with = "Day", description = "The period's last day, such as 2026-11-30")]
    pub until: Date,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewPdf {
    #[schemars(description = "The path of the PDF to sign, which is never changed")]
    pub document: PathBuf,
    #[schemars(description = LANGUAGE.as_str())]
    pub language: String,
    #[serde(default)]
    #[schemars(description = "The stamp's page, the first being 1; the last one if absent")]
    pub page: Option<u64>,
    #[serde(default)]
    #[schemars(
        description = "Millimetres from the page's left edge to the stamp, with y_mm; both absent \
                       take the first free place from the lower right corner"
    )]
    pub x_mm: Option<f64>,
    #[serde(default)]
    #[schemars(description = "Millimetres from the page's top edge to the stamp, with x_mm")]
    pub y_mm: Option<f64>,
    #[serde(default)]
    #[schemars(
        description = "The stamp's width in millimetres; if absent what its words need, up to 55"
    )]
    pub width_mm: Option<f64>,
    #[serde(default = "yes")]
    #[schemars(description = "False leaves the QR code out, for a stamp of words alone")]
    pub qr: bool,
    #[serde(default)]
    #[schemars(description = "Why it is signed, only if the user says so; printed on the stamp")]
    pub reason: Option<String>,
    #[serde(default)]
    #[schemars(description = "Where it is signed, only if the user says so; printed on the stamp")]
    pub location: Option<String>,
    #[serde(default)]
    #[schemars(
        description = "The name of a signature field the PDF came with, one of its open_fields; it \
                       has its own page and place"
    )]
    pub field: Option<String>,
    #[serde(default = "yes")]
    #[schemars(description = "False signs with no stamp on the page")]
    pub visible: bool,
    #[serde(default)]
    #[schemars(description = "The stamp's own words, for a language it does not come in")]
    pub words: Option<StampWords>,
    #[serde(default)]
    #[schemars(
        description = "The path of a font file (.ttf or .otf), for a name in a script the stamp's \
                       own font lacks, such as Chinese"
    )]
    pub font: Option<PathBuf>,
    #[serde(default)]
    #[schemars(description = "The password the PDF opens with, if it has one")]
    pub password: Option<String>,
}

impl PreviewPdf {
    pub fn request(self) -> (PathBuf, SignatureRequest, Option<String>) {
        let request = SignatureRequest {
            visible: self.visible,
            page: self.page,
            x_mm: self.x_mm,
            y_mm: self.y_mm,
            width_mm: self.width_mm,
            qr: self.qr,
            language: self.language,
            words: self.words,
            reason: self.reason,
            location: self.location,
            field: self.field,
            font: self.font,
        };
        (self.document, request, self.password)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignPdf {
    #[schemars(description = "The path of the preview the user approved")]
    pub preview: PathBuf,
    #[serde(default)]
    #[schemars(description = "The password the PDF opens with, if it has one")]
    pub password: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct VerifyPdf {
    #[schemars(description = "The path of the PDF")]
    pub document: PathBuf,
    #[serde(default)]
    #[schemars(description = "The password the PDF opens with, if it has one")]
    pub password: Option<String>,
    #[serde(default)]
    #[schemars(
        description = "The paths of the certificates (PEM or DER) of the authorities the user \
                       trusts, from any country; with none, no authority is trusted"
    )]
    pub authorities: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use eqinvoice::Decimal;
    use serde_json::json;

    use super::*;

    #[test]
    fn an_amount_reads_as_a_number_or_as_text_and_as_nothing_else() {
        let read = |given: Value| serde_json::from_value::<Amount>(given).map(|held| held.0);
        assert_eq!(read(json!(2)).unwrap(), Decimal::TWO);
        assert_eq!(read(json!(1.1)).unwrap().to_string(), "1.1");
        assert_eq!(read(json!("4.347826")).unwrap().to_string(), "4.347826");
        assert!(read(json!("mucho")).is_err() && read(json!(null)).is_err());
        assert!(read(json!(1e20)).is_err() && read(json!("9".repeat(28))).is_err());
    }
}
