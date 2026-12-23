use indexmap::IndexMap;
use jiff::ZonedDateTime;
use jiff::civil::Date;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::codes::codes;
#[cfg(feature = "schema")]
use crate::shapes::Day;

codes! {
    VoucherKind {
        Invoice = "invoice",
        CreditNote = "credit_note",
        DebitNote = "debit_note",
        PurchaseSettlement = "purchase_settlement",
        RemissionGuide = "remission_guide",
        Withholding = "withholding",
    }
}

codes! {
    Environment {
        Test = "test",
        Production = "production",
    }
}

codes! {
    BuyerKind {
        Ruc = "ruc",
        Cedula = "cedula",
        Passport = "passport",
        FinalConsumer = "final_consumer",
        Foreign = "foreign",
    }
}

codes! {
    RetentionTax {
        Income = "1",
        Vat = "2",
        Isd = "6",
    }
}

codes! {
    SubjectType {
        Person = "01",
        Company = "02",
    }
}

codes! {
    PaymentForm {
        WithoutFinancialSystem = "01",
        DebtCompensation = "15",
        DebitCard = "16",
        ElectronicMoney = "17",
        PrepaidCard = "18",
        CreditCard = "19",
        WithFinancialSystem = "20",
        EndorsedSecurities = "21",
    }
}

pub(crate) fn sequential_code(sequential: u64) -> String {
    format!("{sequential:09}")
}

pub fn voucher_number(establishment: &str, point: &str, sequential: u64) -> String {
    format!("{establishment}-{point}-{}", sequential_code(sequential))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Issuer {
    pub legal_name: String,
    pub ruc: String,
    pub head_office_address: String,
    pub keeps_accounts: bool,
    #[serde(default)]
    pub trade_name: Option<String>,
    #[serde(default)]
    pub special_taxpayer: Option<String>,
    #[serde(default)]
    pub withholding_agent: Option<String>,
    #[serde(default)]
    pub rimpe: bool,
    #[serde(default)]
    pub system_provider_ruc: Option<String>,
    #[serde(default)]
    pub popular_business: bool,
}

/// The other party: the buyer, a settlement's supplier, a guide's carrier or the withheld.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Buyer {
    pub kind: BuyerKind,
    #[serde(default)]
    pub identification: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

impl Buyer {
    /// The buyer who gives no name, whom the SRI names itself.
    pub fn final_consumer() -> Self {
        Self {
            kind: BuyerKind::FinalConsumer,
            identification: None,
            name: None,
            email: None,
            address: None,
        }
    }
}

/// One line, already split: every amount before IVA, then the IVA itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Line {
    pub code: String,
    pub description: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub subtotal: Decimal,
    pub vat: Decimal,
    pub rate_code: String,
    pub rate_percentage: Decimal,
}

/// Part of what an invoice was paid with: the SRI's payment form and the amount.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Payment {
    pub form: PaymentForm,
    pub amount: Decimal,
}

/// The payments added up per form, in the order the forms first appear.
fn added_up(payments: &[Payment]) -> Vec<Payment> {
    let mut forms: IndexMap<PaymentForm, Decimal> = IndexMap::new();
    for payment in payments {
        *forms.entry(payment.form).or_default() += payment.amount;
    }
    forms.into_iter().map(|(form, amount)| Payment { form, amount }).collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Modified {
    pub number: String,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub issued_on: Date,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TaxGroup {
    pub code: String,
    pub base: Decimal,
    pub vat: Decimal,
    pub rate: Decimal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Numbered {
    pub kind: VoucherKind,
    pub environment: Environment,
    pub access_key: String,
    pub establishment: String,
    pub point: String,
    pub sequential: u64,
    pub establishment_address: String,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub issued_on: Date,
}

impl Numbered {
    pub fn number(&self) -> String {
        voucher_number(&self.establishment, &self.point, self.sequential)
    }
}

/// The priced kinds; a debit note's lines are its charges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Voucher {
    #[serde(flatten)]
    pub numbered: Numbered,
    pub buyer: Buyer,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub payments: Vec<Payment>,
    #[serde(default)]
    pub modified: Option<Modified>,
    #[serde(default)]
    pub extra: Vec<(String, String)>,
}

impl Voucher {
    pub fn subtotal(&self) -> Decimal {
        self.lines.iter().map(|line| line.subtotal).sum()
    }

    pub fn discount(&self) -> Decimal {
        self.lines.iter().map(|line| line.discount).sum()
    }

    pub fn vat(&self) -> Decimal {
        self.lines.iter().map(|line| line.vat).sum()
    }

    pub fn total(&self) -> Decimal {
        self.subtotal() + self.vat()
    }

    /// The lines added up per IVA rate, in the order the rates first appear.
    pub fn tax_groups(&self) -> Vec<TaxGroup> {
        let mut groups: IndexMap<&str, TaxGroup> = IndexMap::new();
        for line in &self.lines {
            let group = groups.entry(&line.rate_code).or_insert_with(|| TaxGroup {
                code: line.rate_code.clone(),
                base: Decimal::ZERO,
                vat: Decimal::ZERO,
                rate: line.rate_percentage,
            });
            group.base += line.subtotal;
            group.vat += line.vat;
            group.rate = line.rate_percentage;
        }
        groups.into_values().collect()
    }

    pub fn payment_forms(&self) -> Vec<Payment> {
        added_up(&self.payments)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuideItem {
    pub description: String,
    pub quantity: Decimal,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub extra_code: Option<String>,
    #[serde(default)]
    pub details: Vec<(String, String)>,
}

/// A document named by its SRI type code, such as 01 for an invoice, and its number.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Reference {
    pub document_code: String,
    pub number: String,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub issued_on: Date,
    #[serde(default)]
    pub authorization: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Recipient {
    pub identification: String,
    pub name: String,
    pub address: String,
    pub reason: String,
    pub items: Vec<GuideItem>,
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default)]
    pub customs_document: Option<String>,
    #[serde(default)]
    pub supporting: Option<Reference>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemissionGuide {
    #[serde(flatten)]
    pub numbered: Numbered,
    pub carrier: Buyer,
    pub plate: String,
    pub departure: String,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub starts_on: Date,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub ends_on: Date,
    pub recipients: Vec<Recipient>,
    #[serde(default)]
    pub extra: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Retention {
    pub tax: RetentionTax,
    pub code: String,
    pub base: Decimal,
    pub percentage: Decimal,
    pub withheld: Decimal,
}

/// A payment abroad, by the ATS catalog's regime and country codes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Abroad {
    pub regime: String,
    pub country: String,
    pub double_taxation: bool,
    pub withheld_by_law: bool,
    pub preferential: bool,
}

/// The purchase a withholding stands on; `support_code` is the ATS catalog's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SupportDocument {
    pub support_code: String,
    pub document: Reference,
    pub taxes: Vec<TaxGroup>,
    pub retentions: Vec<Retention>,
    pub payments: Vec<Payment>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "Option<Day>"))]
    pub registered_on: Option<Date>,
    #[serde(default)]
    pub abroad: Option<Abroad>,
}

impl SupportDocument {
    pub fn subtotal(&self) -> Decimal {
        self.taxes.iter().map(|tax| tax.base).sum()
    }

    pub fn total(&self) -> Decimal {
        self.subtotal() + self.taxes.iter().map(|tax| tax.vat).sum::<Decimal>()
    }

    pub fn withheld(&self) -> Decimal {
        self.retentions.iter().map(|retention| retention.withheld).sum()
    }

    pub fn payment_forms(&self) -> Vec<Payment> {
        added_up(&self.payments)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Withholding {
    #[serde(flatten)]
    pub numbered: Numbered,
    pub subject: Buyer,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub fiscal_period: Date,
    pub documents: Vec<SupportDocument>,
    #[serde(default)]
    pub related_party: bool,
    #[serde(default)]
    pub subject_type: Option<SubjectType>,
    #[serde(default)]
    pub extra: Vec<(String, String)>,
}

impl Withholding {
    pub fn withheld(&self) -> Decimal {
        self.documents.iter().map(SupportDocument::withheld).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum AnyVoucher {
    Voucher(Voucher),
    RemissionGuide(RemissionGuide),
    Withholding(Withholding),
}

impl AnyVoucher {
    pub fn numbered(&self) -> &Numbered {
        match self {
            Self::Voucher(held) => &held.numbered,
            Self::RemissionGuide(held) => &held.numbered,
            Self::Withholding(held) => &held.numbered,
        }
    }

    pub fn numbered_mut(&mut self) -> &mut Numbered {
        match self {
            Self::Voucher(held) => &mut held.numbered,
            Self::RemissionGuide(held) => &mut held.numbered,
            Self::Withholding(held) => &mut held.numbered,
        }
    }

    pub fn kind(&self) -> VoucherKind {
        self.numbered().kind
    }

    pub fn number(&self) -> String {
        self.numbered().number()
    }

    pub fn party(&self) -> &Buyer {
        match self {
            Self::Voucher(held) => &held.buyer,
            Self::RemissionGuide(held) => &held.carrier,
            Self::Withholding(held) => &held.subject,
        }
    }

    pub fn extra(&self) -> &[(String, String)] {
        match self {
            Self::Voucher(held) => &held.extra,
            Self::RemissionGuide(held) => &held.extra,
            Self::Withholding(held) => &held.extra,
        }
    }

    pub fn extra_mut(&mut self) -> &mut Vec<(String, String)> {
        match self {
            Self::Voucher(held) => &mut held.extra,
            Self::RemissionGuide(held) => &mut held.extra,
            Self::Withholding(held) => &mut held.extra,
        }
    }

    pub fn priced(&self) -> Option<&Voucher> {
        match self {
            Self::Voucher(held) => Some(held),
            _ => None,
        }
    }
}

impl From<Voucher> for AnyVoucher {
    fn from(held: Voucher) -> Self {
        Self::Voucher(held)
    }
}

impl From<RemissionGuide> for AnyVoucher {
    fn from(held: RemissionGuide) -> Self {
        Self::RemissionGuide(held)
    }
}

impl From<Withholding> for AnyVoucher {
    fn from(held: Withholding) -> Self {
        Self::Withholding(held)
    }
}

/// A voucher as the SRI authorized it.
#[derive(Clone, Debug, PartialEq)]
pub struct Issued {
    pub voucher: AnyVoucher,
    pub issuer: Issuer,
    pub authorized_at: ZonedDateTime,
    pub authorization_number: String,
    pub total: Decimal,
    pub ice: Decimal,
    pub irbpnr: Decimal,
    pub tip: Option<Decimal>,
}
