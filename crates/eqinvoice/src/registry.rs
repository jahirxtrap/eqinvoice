use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::errors::{Result, invalid, unavailable};
use crate::http::Client;
use crate::model::Issuer;
use crate::protocol::{
    ACTIVE_TAXPAYER, ESTABLISHMENTS_PATH, OPEN_ESTABLISHMENT, POPULAR_BUSINESS, REGISTRY_HOST,
    RIMPE_REGIME, TAXPAYER_PATH, YES,
};

const NO_CONTENT: u16 = 204;
const CLIENT_FAILURE: u16 = 400;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Establishment {
    pub number: String,
    pub address: String,
    pub trade_name: Option<String>,
    pub head_office: bool,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Taxpayer {
    pub ruc: String,
    pub legal_name: String,
    pub active: bool,
    pub regime: String,
    pub keeps_accounts: bool,
    pub withholding_agent: bool,
    pub special_taxpayer: bool,
    pub activity: String,
    pub establishments: Vec<Establishment>,
    #[serde(default)]
    pub category: String,
}

/// What an issuer adds to what the registry holds of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssuerDetails {
    pub trade_name: Option<String>,
    pub withholding_agent: Option<String>,
    pub special_taxpayer: Option<String>,
    pub system_provider_ruc: Option<String>,
}

impl Taxpayer {
    pub fn establishment(&self, number: &str) -> Option<&Establishment> {
        self.establishments.iter().find(|held| held.number == number)
    }

    pub fn head_office(&self) -> Option<&Establishment> {
        self.establishments.iter().find(|held| held.head_office)
    }

    /// The issuer its vouchers name; only an agent or special taxpayer brings its number.
    pub fn issuer(&self, details: IssuerDetails) -> Result<Issuer> {
        let ruc = &self.ruc;
        let given = |value: &Option<String>| value.as_ref().is_some_and(|held| !held.is_empty());
        let office = self
            .head_office()
            .ok_or_else(|| invalid(format!("The registry lists no head office for {ruc}")))?;
        let refusal = match (self.withholding_agent, given(&details.withholding_agent)) {
            (true, false) => Some("is a withholding agent: its resolution is required"),
            (false, true) => Some("is no withholding agent in the SRI's registry"),
            _ => match (self.special_taxpayer, given(&details.special_taxpayer)) {
                (true, false) => Some("is a special taxpayer: its number is required"),
                (false, true) => Some("is no special taxpayer in the SRI's registry"),
                _ => None,
            },
        };
        if let Some(refusal) = refusal {
            return Err(invalid(format!("{ruc} {refusal}")));
        }
        Ok(Issuer {
            legal_name: self.legal_name.clone(),
            ruc: ruc.clone(),
            head_office_address: office.address.clone(),
            keeps_accounts: self.keeps_accounts,
            trade_name: details.trade_name,
            special_taxpayer: details.special_taxpayer,
            withholding_agent: details.withholding_agent,
            rimpe: self.regime == RIMPE_REGIME,
            system_provider_ruc: details.system_provider_ruc,
            popular_business: self.category == POPULAR_BUSINESS,
        })
    }
}

/// Where a RUC is looked up; None for one nobody holds.
pub trait Registry {
    fn find(&self, ruc: &str) -> Result<Option<Taxpayer>>;
}

type Listed = Map<String, Value>;

fn written(held: &Listed, name: &str) -> String {
    match held.get(name) {
        None | Some(Value::Null | Value::Bool(false)) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn read_establishment(listed: &Listed) -> Establishment {
    Establishment {
        number: written(listed, "numeroEstablecimiento"),
        address: written(listed, "direccionCompleta"),
        trade_name: Some(written(listed, "nombreFantasiaComercial"))
            .filter(|name| !name.is_empty()),
        head_office: written(listed, "matriz") == YES,
        open: written(listed, "estado") == OPEN_ESTABLISHMENT,
    }
}

fn read_taxpayer(held: &Listed, listed: &[Listed]) -> Taxpayer {
    Taxpayer {
        ruc: written(held, "numeroRuc"),
        legal_name: written(held, "razonSocial"),
        active: written(held, "estadoContribuyenteRuc") == ACTIVE_TAXPAYER,
        regime: written(held, "regimen"),
        keeps_accounts: written(held, "obligadoLlevarContabilidad") == YES,
        withholding_agent: written(held, "agenteRetencion") == YES,
        special_taxpayer: written(held, "contribuyenteEspecial") == YES,
        activity: written(held, "actividadEconomicaPrincipal"),
        establishments: listed.iter().map(read_establishment).collect(),
        category: written(held, "categoria"),
    }
}

/// The SRI's public registry of taxpayers.
pub struct SriRegistry {
    client: Client,
}

impl SriRegistry {
    pub fn new(timeout: Duration) -> Self {
        Self::at(REGISTRY_HOST, timeout)
    }

    /// The registry at another address, such as a test server's.
    pub fn at(host: &str, timeout: Duration) -> Self {
        Self { client: Client::new(host, timeout) }
    }

    fn list(&self, path: &str, query: (&str, &str)) -> Result<Vec<Listed>> {
        let answer = self.client.get(path, query)?;
        if answer.status == NO_CONTENT {
            return Ok(Vec::new());
        }
        if answer.status >= CLIENT_FAILURE {
            return Err(unavailable(format!("{} from the SRI's registry", answer.status)));
        }
        serde_json::from_slice(&answer.body).map_err(|unreadable| {
            unavailable(format!("the SRI's registry answered no list it holds: {unreadable}"))
        })
    }
}

impl Registry for SriRegistry {
    fn find(&self, ruc: &str) -> Result<Option<Taxpayer>> {
        let held = self.list(TAXPAYER_PATH, ("ruc", ruc))?;
        let Some(found) = held.first() else {
            return Ok(None);
        };
        let listed = self.list(ESTABLISHMENTS_PATH, ("numeroRuc", ruc))?;
        Ok(Some(read_taxpayer(found, &listed)))
    }
}

/// A registry that holds the taxpayers it is given.
#[derive(Clone, Debug, Default)]
pub struct SimulatedRegistry {
    held: HashMap<String, Taxpayer>,
}

impl SimulatedRegistry {
    pub fn new(taxpayers: impl IntoIterator<Item = Taxpayer>) -> Self {
        Self {
            held: taxpayers.into_iter().map(|taxpayer| (taxpayer.ruc.clone(), taxpayer)).collect(),
        }
    }
}

impl Registry for SimulatedRegistry {
    fn find(&self, ruc: &str) -> Result<Option<Taxpayer>> {
        Ok(self.held.get(ruc).cloned())
    }
}
