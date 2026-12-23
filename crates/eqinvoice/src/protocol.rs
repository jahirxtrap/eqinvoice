use jiff::tz::{Offset, TimeZone};
use rust_decimal::Decimal;
use rust_decimal::dec;

use crate::model::{BuyerKind, Environment, VoucherKind};

/// What the SRI fixes for one kind of voucher: its codes, its tags and its schema.
pub(crate) struct KindFacts {
    pub document_code: &'static str,
    pub root: &'static str,
    pub info: &'static str,
    pub schema: Schema,
    pub party: Option<&'static str>,
    pub code_tag: Option<&'static str>,
    pub total_tag: Option<&'static str>,
    pub tax_totals: Option<&'static str>,
}

pub(crate) struct Schema {
    pub file: &'static str,
    pub text: &'static str,
}

impl Schema {
    pub fn version(&self) -> &'static str {
        let (_, version) = self.file.rsplit_once("_V").unwrap_or_default();
        version.trim_end_matches(".xsd")
    }
}

macro_rules! schema {
    ($file:literal) => {
        Schema { file: $file, text: include_str!(concat!("../schemas/", $file)) }
    };
}

pub(crate) const SIGNATURE_SCHEMA: Schema = schema!("xmldsig-core-schema.xsd");

static INVOICE: KindFacts = KindFacts {
    document_code: "01",
    root: "factura",
    info: "infoFactura",
    schema: schema!("factura_V1.1.0.xsd"),
    party: Some("Comprador"),
    code_tag: Some("codigoPrincipal"),
    total_tag: Some("importeTotal"),
    tax_totals: Some("totalConImpuestos/totalImpuesto"),
};
static PURCHASE_SETTLEMENT: KindFacts = KindFacts {
    document_code: "03",
    root: "liquidacionCompra",
    info: "infoLiquidacionCompra",
    schema: schema!("LiquidacionCompra_V1.1.0.xsd"),
    party: Some("Proveedor"),
    code_tag: Some("codigoPrincipal"),
    total_tag: Some("importeTotal"),
    tax_totals: Some("totalConImpuestos/totalImpuesto"),
};
static CREDIT_NOTE: KindFacts = KindFacts {
    document_code: "04",
    root: "notaCredito",
    info: "infoNotaCredito",
    schema: schema!("NotaCredito_V1.1.0.xsd"),
    party: Some("Comprador"),
    code_tag: Some("codigoInterno"),
    total_tag: Some("valorModificacion"),
    tax_totals: Some("totalConImpuestos/totalImpuesto"),
};
static DEBIT_NOTE: KindFacts = KindFacts {
    document_code: "05",
    root: "notaDebito",
    info: "infoNotaDebito",
    schema: schema!("NotaDebito_V1.0.0.xsd"),
    party: Some("Comprador"),
    code_tag: None,
    total_tag: Some("valorTotal"),
    tax_totals: Some("impuestos/impuesto"),
};
static REMISSION_GUIDE: KindFacts = KindFacts {
    document_code: "06",
    root: "guiaRemision",
    info: "infoGuiaRemision",
    schema: schema!("GuiaRemision_V1.1.0.xsd"),
    party: None,
    code_tag: None,
    total_tag: None,
    tax_totals: None,
};
static WITHHOLDING: KindFacts = KindFacts {
    document_code: "07",
    root: "comprobanteRetencion",
    info: "infoCompRetencion",
    schema: schema!("ComprobanteRetencion_V2.0.0.xsd"),
    party: Some("SujetoRetenido"),
    code_tag: None,
    total_tag: None,
    tax_totals: None,
};

impl VoucherKind {
    pub(crate) fn facts(self) -> &'static KindFacts {
        match self {
            Self::Invoice => &INVOICE,
            Self::PurchaseSettlement => &PURCHASE_SETTLEMENT,
            Self::CreditNote => &CREDIT_NOTE,
            Self::DebitNote => &DEBIT_NOTE,
            Self::RemissionGuide => &REMISSION_GUIDE,
            Self::Withholding => &WITHHOLDING,
        }
    }

    /// The SRI's type code, such as 01 for an invoice.
    pub fn document_code(self) -> &'static str {
        self.facts().document_code
    }

    pub(crate) fn is_note(self) -> bool {
        matches!(self, Self::CreditNote | Self::DebitNote)
    }
}

impl Environment {
    pub(crate) fn sri_code(self) -> &'static str {
        match self {
            Self::Test => "1",
            Self::Production => "2",
        }
    }

    pub(crate) fn sri_name(self) -> &'static str {
        match self {
            Self::Test => "PRUEBAS",
            Self::Production => "PRODUCCIÓN",
        }
    }

    pub(crate) fn host(self) -> &'static str {
        match self {
            Self::Test => "https://celcer.sri.gob.ec",
            Self::Production => "https://cel.sri.gob.ec",
        }
    }

    pub(crate) fn from_sri_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|held| held.sri_code() == code)
    }
}

impl BuyerKind {
    pub(crate) fn sri_code(self) -> &'static str {
        match self {
            Self::Ruc => "04",
            Self::Cedula => "05",
            Self::Passport => "06",
            Self::FinalConsumer => "07",
            Self::Foreign => "08",
        }
    }

    pub(crate) fn from_sri_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|held| held.sri_code() == code)
    }
}

pub(crate) const RECEPTION_PATH: &str =
    "/comprobantes-electronicos-ws/RecepcionComprobantesOffline";
pub(crate) const AUTHORIZATION_PATH: &str =
    "/comprobantes-electronicos-ws/AutorizacionComprobantesOffline";
pub(crate) const RECEPTION_NS: &str = "http://ec.gob.sri.ws.recepcion";
pub(crate) const AUTHORIZATION_NS: &str = "http://ec.gob.sri.ws.autorizacion";
pub(crate) const SOAP_NS: &str = "http://schemas.xmlsoap.org/soap/envelope/";

pub(crate) const NORMAL_EMISSION: &str = "1";
pub(crate) const VOUCHER_ID: &str = "comprobante";
pub(crate) const LOCAL_PAYMENT: &str = "01";
pub(crate) const ABROAD_PAYMENT: &str = "02";
pub(crate) const BATCH_ROOT: &str = "lote";
pub(crate) const BATCH_VERSION: &str = "1.0.0";
pub const MOST_BATCH_VOUCHERS: usize = 50;
pub const MOST_BATCH_BYTES: usize = 500 * 1024;
pub const MOST_VOUCHER_BYTES: usize = 320 * 1024;
pub const MOST_EXTRA_FIELDS: usize = 15;
pub const MOST_EXTRA_CHARACTERS: usize = 300;
pub(crate) const FINAL_CONSUMER_ID: &str = "9999999999999";
pub(crate) const FINAL_CONSUMER_NAME: &str = "CONSUMIDOR FINAL";
pub(crate) const CURRENCY_NAME: &str = "DOLAR";
pub(crate) const RIMPE_TAG: &str = "contribuyenteRimpe";
pub(crate) const RIMPE_LEGEND: &str = "CONTRIBUYENTE RÉGIMEN RIMPE";
pub(crate) const POPULAR_BUSINESS_LEGEND: &str = "CONTRIBUYENTE NEGOCIO POPULAR - RÉGIMEN RIMPE";
pub const EMAIL_FIELD: &str = "Email";
pub const SYSTEM_PROVIDER_FIELD: &str = "RUC Proveedor";
pub(crate) const YES: &str = "SI";
pub(crate) const NO: &str = "NO";

pub(crate) const VAT_TAX: &str = "2";
pub(crate) const ICE_TAX: &str = "3";
pub(crate) const IRBPNR_TAX: &str = "5";
pub(crate) const ZERO_VAT_RATE: &str = "0";

/// The SRI's IVA rates by their code.
pub const VAT_RATES: &[(&str, Decimal)] = &[
    (ZERO_VAT_RATE, dec!(0)),
    ("2", dec!(12)),
    ("3", dec!(14)),
    ("4", dec!(15)),
    ("5", dec!(5)),
    ("6", dec!(0)),
    ("7", dec!(0)),
    ("8", dec!(8)),
    ("10", dec!(13)),
];

/// The SRI's IVA retention percentages by their code.
pub const VAT_RETENTION_RATES: &[(&str, Decimal)] = &[
    ("9", dec!(10)),
    ("10", dec!(20)),
    ("1", dec!(30)),
    ("11", dec!(50)),
    ("2", dec!(70)),
    ("3", dec!(100)),
    ("7", dec!(0)),
    ("8", dec!(0)),
];

pub(crate) const DATE_FORMAT: &str = "%d/%m/%Y";
pub(crate) const FISCAL_PERIOD_FORMAT: &str = "%m/%Y";
pub(crate) const ACCESS_KEY_DATE: &str = "%d%m%Y";
const CLOCK_HOURS: i8 = -5;

/// The SRI's clock, mainland Ecuador's.
pub(crate) fn clock() -> TimeZone {
    TimeZone::fixed(Offset::constant(CLOCK_HOURS))
}

pub(crate) const RECEIVED: &str = "RECIBIDA";
pub(crate) const RETURNED: &str = "DEVUELTA";
pub(crate) const AUTHORIZED: &str = "AUTORIZADO";
pub(crate) const NOT_AUTHORIZED: &str = "NO AUTORIZADO";
pub(crate) const ALREADY_REGISTERED: &str = "43";
pub(crate) const SEQUENTIAL_REGISTERED: &str = "45";
pub(crate) const SEQUENTIAL_REGISTERED_TEXT: &str = "SECUENCIAL REGISTRADO";
pub(crate) const STILL_PROCESSING: &str = "70";
pub(crate) const MESSAGE_ERROR: &str = "ERROR";

pub(crate) const REGISTRY_HOST: &str = "https://srienlinea.sri.gob.ec";
pub(crate) const TAXPAYER_PATH: &str =
    "/sri-catastro-sujeto-servicio-internet/rest/ConsolidadoContribuyente/obtenerPorNumerosRuc";
pub(crate) const ESTABLISHMENTS_PATH: &str =
    "/sri-catastro-sujeto-servicio-internet/rest/Establecimiento/consultarPorNumeroRuc";
pub(crate) const ACTIVE_TAXPAYER: &str = "ACTIVO";
pub(crate) const OPEN_ESTABLISHMENT: &str = "ABIERTO";
pub(crate) const RIMPE_REGIME: &str = "RIMPE";
pub(crate) const POPULAR_BUSINESS: &str = "NEGOCIO POPULAR";

/// The library by name, version and repository, as the SRI's servers see it.
pub(crate) const USER_AGENT: &str = concat!(
    env!("CARGO_PKG_NAME"),
    "/",
    env!("CARGO_PKG_VERSION"),
    " (+",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);

pub(crate) fn listed(table: &[(&str, Decimal)], code: &str) -> Option<Decimal> {
    table.iter().find(|(held, _)| *held == code).map(|(_, rate)| *rate)
}

/// The name and identification a voucher writes for its party.
pub(crate) fn party_shown<'a>(
    kind: BuyerKind,
    name: Option<&'a str>,
    identification: Option<&'a str>,
) -> (&'a str, &'a str) {
    let named = |value: Option<&'a str>, otherwise: &'static str| match value {
        Some(value) if kind != BuyerKind::FinalConsumer && !value.is_empty() => value,
        _ => otherwise,
    };
    (named(name, FINAL_CONSUMER_NAME), named(identification, FINAL_CONSUMER_ID))
}
