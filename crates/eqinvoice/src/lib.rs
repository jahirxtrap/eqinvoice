mod access_key;
mod amount;
mod certificate;
mod codes;
mod credential;
mod document;
mod drawing;
mod errors;
mod http;
mod model;
pub mod pdf;
mod pricing;
mod protocol;
mod record;
mod registry;
pub mod ride;
mod sales;
mod schema;
mod service;
#[cfg(feature = "schema")]
pub mod shapes;
mod signature;
mod xml;

pub use rust_decimal::Decimal;

pub use access_key::{access_key, check_digit, issue_date};
pub use amount::{admitted, cents};
pub use certificate::SignatureDetails;
pub use credential::{
    Credential, SIMULATED_SUBJECT, issued_to, load_credential, read_credential,
    simulated_credential, usable,
};
pub use document::{build, check_extra_field, issuer_legend, rimpe_legend};
pub use errors::{CredentialProblem, Error, Result};
pub use http::TIMEOUT;
pub use model::{
    Abroad, AnyVoucher, Buyer, BuyerKind, Environment, GuideItem, Issued, Issuer, Line, Modified,
    Numbered, Payment, PaymentForm, Recipient, Reference, RemissionGuide, Retention, RetentionTax,
    SubjectType, SupportDocument, TaxGroup, Voucher, VoucherKind, Withholding, voucher_number,
};
pub use pricing::{price_line, tax_on, withhold};
pub use protocol::{
    EMAIL_FIELD, MOST_BATCH_BYTES, MOST_BATCH_VOUCHERS, MOST_EXTRA_CHARACTERS, MOST_EXTRA_FIELDS,
    MOST_VOUCHER_BYTES, SYSTEM_PROVIDER_FIELD, VAT_RATES, VAT_RETENTION_RATES,
};
pub use record::{read, read_voucher};
pub use registry::{
    Establishment, IssuerDetails, Registry, SimulatedRegistry, SriRegistry, Taxpayer,
};
pub use sales::{PeriodSales, RateSales, issued_between, period_sales};
pub use schema::validate;
pub use service::{Authorization, Message, Reception, SimulatedSri, Sri, SriWebServices, batch};
pub use signature::{sign, sign_voucher};
