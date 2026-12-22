use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{Result, unusable};

const SPANISH: &str = include_str!("../../labels/es.json");

type Named = IndexMap<String, String>;

/// The words a printed copy is written with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Labels {
    pub documents: Named,
    pub document_codes: Named,
    pub address: String,
    pub charges: Named,
    pub carrier_id: String,
    pub carrier_name: String,
    pub plate: String,
    pub departure: String,
    pub starts_on: String,
    pub ends_on: String,
    pub supporting: String,
    pub supporting_issued_on: String,
    pub supporting_authorization: String,
    pub transfer_reason: String,
    pub destination: String,
    pub recipient_id: String,
    pub recipient_name: String,
    pub customs_document: String,
    pub destination_establishment: String,
    pub route: String,
    pub items: Named,
    pub fiscal_period: String,
    pub retentions: Named,
    pub retention_taxes: Named,
    pub withheld_total: String,
    pub ruc: String,
    pub number: String,
    pub authorization_number: String,
    pub authorized_at: String,
    pub environment: String,
    pub environments: Named,
    pub emission: String,
    pub normal_emission: String,
    pub access_key: String,
    pub head_office: String,
    pub branch: String,
    pub special_taxpayer: String,
    pub keeps_accounts: String,
    pub yes: String,
    pub no: String,
    pub withholding_agent: String,
    pub buyer_name: String,
    pub buyer_id: String,
    pub issued_on: String,
    pub modified: String,
    pub modified_issued_on: String,
    pub reason: String,
    pub columns: Named,
    pub extra: String,
    pub payment_form: String,
    pub value: String,
    pub payment_forms: Named,
    pub subtotal_rated: String,
    pub subtotal_unrated: Named,
    pub subtotal: String,
    pub ice: String,
    pub irbpnr: String,
    pub tip: String,
    pub discount: String,
    pub vat_rated: String,
    pub total: String,
}

impl Labels {
    /// The labels a JSON object holds, in the shape of the default ones.
    pub fn from_json(held: Value) -> Result<Self> {
        serde_json::from_value(held)
            .map_err(|broken| unusable(format!("The labels do not have their shape: {broken}")))
    }
}

/// A labels file of the same shape as the default one.
pub fn read_labels(path: &Path) -> Result<Labels> {
    let broken = |reason: String| {
        unusable(format!("The labels {} could not be read: {reason}", path.display()))
    };
    let text = fs::read_to_string(path).map_err(|missing| broken(missing.to_string()))?;
    Labels::from_json(serde_json::from_str(&text).map_err(|bad| broken(bad.to_string()))?)
}

/// The Spanish words the SRI prints.
pub fn default_labels() -> &'static Labels {
    static LABELS: LazyLock<Labels> = LazyLock::new(|| {
        serde_json::from_str(SPANISH).expect("the default labels have their own shape")
    });
    &LABELS
}

/// The label under a code, or the code itself where the table does not list it.
pub(super) fn named<'a>(table: &'a Named, code: &'a str) -> &'a str {
    table.get(code).map_or(code, String::as_str)
}

/// A label with its rate filled in.
pub(super) fn rated(template: &str, rate: &str) -> String {
    template.replace("{{rate}}", rate)
}
