use std::path::PathBuf;

use eqinvoice::shapes::Instant;
use eqinvoice::{
    AnyVoucher, Buyer, Environment, Issuer, Line, Message, Modified, Numbered, Payment,
    PaymentForm, PeriodSales, Voucher, VoucherKind, issue_date,
};
use jiff::Timestamp;
use jiff::civil::Date;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a draft holds in place of its numbering, which issuing takes from the profile.
pub fn unnumbered(kind: VoucherKind, on: Date) -> Numbered {
    Numbered {
        kind,
        environment: Environment::Test,
        access_key: String::new(),
        establishment: String::new(),
        point: String::new(),
        sequential: 0,
        establishment_address: String::new(),
        issued_on: on,
    }
}

/// The voucher paid whole with one form.
pub fn paid(mut voucher: Voucher, form: PaymentForm) -> Voucher {
    voucher.payments = vec![Payment { form, amount: voucher.total() }];
    voucher
}

/// Why a voucher went out under a number other than the one it was first signed with.
pub fn renumbered(number: &str, replaced: &[String]) -> Option<String> {
    (!replaced.is_empty()).then(|| {
        format!(
            "The number changed to {number}: the SRI already had {} registered under another \
             access key",
            replaced.join(", ")
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    Pending,
    Authorized,
    Refused,
}

/// A brand's own name size and gap, as fractions of its mark; the library's when absent.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Sizing {
    #[serde(default)]
    pub name_size: Option<f64>,
    #[serde(default)]
    pub gap: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Profile {
    pub issuer: Issuer,
    pub environment: Environment,
    pub establishment: String,
    pub point: String,
    pub establishment_address: String,
}

/// Fields of a voucher's additional information, by name and value.
pub type Extra = Vec<(String, String)>;

/// A field the book adds to every new draft of its kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StandingField {
    pub name: String,
    pub value: String,
    pub kinds: Vec<VoucherKind>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Draft {
    pub identifier: String,
    pub voucher: AnyVoucher,
    #[schemars(with = "Instant")]
    pub created_at: Timestamp,
}

/// A draft as 1.1 kept it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LegacyDraft {
    identifier: String,
    kind: VoucherKind,
    buyer: Buyer,
    lines: Vec<Line>,
    payment_form: Option<PaymentForm>,
    modified: Option<Modified>,
    created_at: Timestamp,
}

impl From<LegacyDraft> for Draft {
    fn from(held: LegacyDraft) -> Self {
        let voucher = Voucher {
            numbered: unnumbered(held.kind, issue_date(held.created_at)),
            buyer: held.buyer,
            lines: held.lines,
            payments: Vec::new(),
            modified: held.modified,
            extra: Vec::new(),
        };
        let voucher = match held.payment_form {
            Some(form) => paid(voucher, form),
            None => voucher,
        };
        Self { identifier: held.identifier, voucher: voucher.into(), created_at: held.created_at }
    }
}

/// A draft as any version kept it.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum KeptDraft {
    Draft(Draft),
    Legacy(LegacyDraft),
}

impl From<KeptDraft> for Draft {
    fn from(held: KeptDraft) -> Self {
        match held {
            KeptDraft::Draft(draft) => draft,
            KeptDraft::Legacy(draft) => draft.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Previewed {
    pub draft: Draft,
    pub voucher: AnyVoucher,
    pub preview: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Filed {
    pub voucher: AnyVoucher,
    pub standing: Standing,
    pub signed: PathBuf,
    pub authorized: Option<PathBuf>,
    pub printed: Option<PathBuf>,
    pub messages: Vec<Message>,
    pub replaced: Vec<String>,
    pub renumbered: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct PendingVoucher {
    pub kind: VoucherKind,
    pub number: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct SalesReport {
    pub sales: PeriodSales,
    pub pending: Vec<PendingVoucher>,
}
