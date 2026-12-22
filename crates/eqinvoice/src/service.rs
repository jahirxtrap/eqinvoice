use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use indexmap::IndexMap;
use jiff::fmt::temporal::Pieces;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use serde::{Deserialize, Serialize};

use crate::errors::{Result, invalid, unavailable};
use crate::http::Client;
use crate::model::Environment;
use crate::protocol::{
    ALREADY_REGISTERED, AUTHORIZATION_NS, AUTHORIZATION_PATH, AUTHORIZED, BATCH_ROOT,
    BATCH_VERSION, MESSAGE_ERROR, MOST_BATCH_BYTES, MOST_BATCH_VOUCHERS, NOT_AUTHORIZED, RECEIVED,
    RECEPTION_NS, RECEPTION_PATH, RETURNED, SEQUENTIAL_REGISTERED, SEQUENTIAL_REGISTERED_TEXT,
    SOAP_NS, STILL_PROCESSING, clock,
};
use crate::xml::Element;

const SERVER_FAILURE: u16 = 500;
const INSTANT: &str = "%Y-%m-%dT%H:%M:%S%:z";
const NUMBERING_TAGS: [&str; 6] = ["ambiente", "ruc", "codDoc", "estab", "ptoEmi", "secuencial"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Message {
    pub identifier: String,
    pub text: String,
    pub detail: String,
    pub kind: String,
}

/// What the reception service answered to a signed document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reception {
    pub received: bool,
    pub messages: Vec<Message>,
}

impl Reception {
    fn says(&self, identifiers: &[&str]) -> bool {
        self.messages.iter().any(|message| identifiers.contains(&message.identifier.as_str()))
    }

    /// Sent before, so its answer waits at the authorization service.
    pub fn already_there(&self) -> bool {
        self.says(&[ALREADY_REGISTERED, STILL_PROCESSING])
    }

    /// Returned with its number already registered under another access key; nothing was kept.
    pub fn number_taken(&self) -> bool {
        self.says(&[SEQUENTIAL_REGISTERED])
    }
}

/// How the SRI authorized a voucher or why it did not, with its record as it answered it.
#[derive(Clone, Debug, PartialEq)]
pub struct Authorization {
    pub authorized: bool,
    pub authorized_at: Option<ZonedDateTime>,
    pub record: String,
    pub messages: Vec<Message>,
}

/// The SRI's two services: it receives a signed document and says how it stands.
pub trait Sri {
    fn send(&self, document: &[u8]) -> Result<Reception>;

    /// How the voucher stands at the authorization service; None while still processing.
    fn authorize(&self, access_key: &str) -> Result<Option<Authorization>>;
}

/// Signed vouchers in one lote under its own access key, sent like a voucher.
pub fn batch(documents: &[Vec<u8>], ruc: &str, access_key: &str) -> Result<Vec<u8>> {
    if documents.is_empty() || documents.len() > MOST_BATCH_VOUCHERS {
        return Err(invalid(format!("A lote carries from 1 to {MOST_BATCH_VOUCHERS} vouchers")));
    }
    let mut held = Element::new("comprobantes");
    for document in documents {
        let text = std::str::from_utf8(document)
            .map_err(|broken| invalid(format!("A voucher of the lote is not UTF-8: {broken}")))?;
        held.push(Element::data("comprobante", text));
    }
    let mut lote = Element::new(BATCH_ROOT).with("version", BATCH_VERSION);
    lote.add("claveAcceso", access_key);
    lote.add("ruc", ruc);
    lote.push(held);
    let written = lote.document()?.into_bytes();
    if written.len() > MOST_BATCH_BYTES {
        return Err(invalid(format!(
            "A lote weighs at most {MOST_BATCH_BYTES} bytes, not {}",
            written.len()
        )));
    }
    Ok(written)
}

/// An instant as the SRI writes it, read on its own clock where it says no offset.
pub(crate) fn instant(written: &str) -> Option<ZonedDateTime> {
    let pieces = Pieces::parse(written).ok()?;
    let local = pieces.date().to_datetime(pieces.time()?);
    let zone = pieces.to_numeric_offset().map_or_else(clock, TimeZone::fixed);
    local.to_zoned_datetime(zone).ok()
}

fn messages(element: Option<&Element>) -> Vec<Message> {
    let nested = element.map(|held| held.deep_all("mensaje")).unwrap_or_default();
    nested
        .into_iter()
        .filter(|message| message.children().next().is_some())
        .map(|message| Message {
            identifier: message.text_at("identificador"),
            text: message.text_at("mensaje"),
            detail: message.text_at("informacionAdicional"),
            kind: message.text_at("tipo"),
        })
        .collect()
}

fn envelope(namespace: &str, operation: &str, argument: &str, value: &str) -> Result<String> {
    Element::new("soapenv:Envelope")
        .with("xmlns:soapenv", SOAP_NS)
        .with("xmlns:ec", namespace)
        .holding([
            Element::new("soapenv:Header"),
            Element::new("soapenv:Body")
                .holding([Element::new(format!("ec:{operation}"))
                    .holding([Element::leaf(argument, value)])]),
        ])
        .document()
}

/// The SRI's record as it answered it, with the voucher inside kept as character data.
fn kept(answered: &Element) -> Element {
    Element::new("autorizacion").holding(answered.children().map(|child| {
        if child.tag == "comprobante" {
            Element::data("comprobante", child.text())
        } else {
            child.clone()
        }
    }))
}

fn standing(records: &[&Element]) -> Result<Option<Authorization>> {
    let authorized = records.iter().find(|record| record.text_at("estado") == AUTHORIZED);
    let Some(chosen) = authorized.or(records.last()) else {
        return Ok(None);
    };
    let state = chosen.text_at("estado");
    if ![AUTHORIZED, NOT_AUTHORIZED].contains(&state.as_str()) {
        return Ok(None);
    }
    Ok(Some(Authorization {
        authorized: state == AUTHORIZED,
        authorized_at: instant(&chosen.text_at("fechaAutorizacion")),
        record: kept(chosen).document()?,
        messages: messages(chosen.find("mensajes")),
    }))
}

fn voucher_key(record: &Element) -> String {
    let inner = Element::parse(&record.text_at("comprobante")).ok();
    inner
        .map(|voucher| voucher.text_at("infoTributaria/claveAcceso"))
        .filter(|key| !key.is_empty())
        .unwrap_or_else(|| record.text_at("numeroAutorizacion"))
}

/// The SRI's web services in one environment.
pub struct SriWebServices {
    pub environment: Environment,
    client: Client,
}

impl SriWebServices {
    pub fn new(environment: Environment, timeout: Duration) -> Self {
        Self::at(environment.host(), environment, timeout)
    }

    /// The services of an environment at another address, such as a test server's.
    pub fn at(host: &str, environment: Environment, timeout: Duration) -> Self {
        Self { environment, client: Client::new(host, timeout) }
    }

    fn ask(&self, path: &str, body: &str) -> Result<Element> {
        let answer = self.client.post(path, body)?;
        if answer.status >= SERVER_FAILURE {
            return Err(unavailable(format!("{} from the SRI", answer.status)));
        }
        Element::parse_bytes(&answer.body).map_err(|unreadable| {
            unavailable(format!("the SRI answered something that is not XML: {unreadable}"))
        })
    }

    /// How each voucher of a lote stands, by its own access key; none while still processing.
    pub fn authorize_batch(&self, access_key: &str) -> Result<IndexMap<String, Authorization>> {
        let asked = envelope(
            AUTHORIZATION_NS,
            "autorizacionComprobanteLote",
            "claveAccesoLote",
            access_key,
        )?;
        let answer = self.ask(AUTHORIZATION_PATH, &asked)?;
        let mut records: IndexMap<String, Vec<&Element>> = IndexMap::new();
        for held in answer.deep_all("RespuestaAutorizacionLote") {
            for record in held.all("autorizaciones/autorizacion") {
                records.entry(voucher_key(record)).or_default().push(record);
            }
        }
        let mut answers = IndexMap::new();
        for (key, held) in records {
            if let Some(found) = standing(&held)? {
                answers.insert(key, found);
            }
        }
        Ok(answers)
    }
}

impl Sri for SriWebServices {
    fn send(&self, document: &[u8]) -> Result<Reception> {
        let payload = STANDARD.encode(document);
        let asked = envelope(RECEPTION_NS, "validarComprobante", "xml", &payload)?;
        let answer = self.ask(RECEPTION_PATH, &asked)?;
        let held = answer.deep("RespuestaRecepcionComprobante");
        let state = held.map(|held| held.text_at("estado")).unwrap_or_default();
        if ![RECEIVED, RETURNED].contains(&state.as_str()) {
            return Err(unavailable(format!(
                "the reception service answered without a state: '{state}'"
            )));
        }
        Ok(Reception {
            received: state == RECEIVED,
            messages: messages(held.and_then(|held| held.find("comprobantes"))),
        })
    }

    fn authorize(&self, access_key: &str) -> Result<Option<Authorization>> {
        let asked = envelope(
            AUTHORIZATION_NS,
            "autorizacionComprobante",
            "claveAccesoComprobante",
            access_key,
        )?;
        let answer = self.ask(AUTHORIZATION_PATH, &asked)?;
        let records: Vec<_> = answer
            .deep_all("RespuestaAutorizacionComprobante")
            .into_iter()
            .flat_map(|held| held.all("autorizaciones/autorizacion"))
            .collect();
        standing(&records)
    }
}

#[derive(Default)]
struct Inbox {
    received: HashMap<String, Vec<u8>>,
    numbers: HashMap<[String; 6], String>,
    batches: HashMap<String, Vec<String>>,
}

type Clock = Box<dyn Fn() -> Timestamp + Send + Sync>;

/// An SRI on the spot: it authorizes what it receives and returns a number sent twice.
pub struct SimulatedSri {
    clock: Clock,
    inbox: Mutex<Inbox>,
}

impl Default for SimulatedSri {
    fn default() -> Self {
        Self::new(Timestamp::now)
    }
}

impl SimulatedSri {
    pub fn new(clock: impl Fn() -> Timestamp + Send + Sync + 'static) -> Self {
        Self { clock: Box::new(clock), inbox: Mutex::default() }
    }

    fn inbox(&self) -> std::sync::MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn authorize_batch(&self, access_key: &str) -> Result<IndexMap<String, Authorization>> {
        let keys = self.inbox().batches.get(access_key).cloned().unwrap_or_default();
        let mut answers = IndexMap::new();
        for key in keys {
            if let Some(found) = self.authorize(&key)? {
                answers.insert(key, found);
            }
        }
        Ok(answers)
    }

    fn receive(&self, voucher: &Element, document: &[u8]) -> Reception {
        let key = voucher.text_at("infoTributaria/claveAcceso");
        let number = NUMBERING_TAGS.map(|tag| voucher.text_at(&format!("infoTributaria/{tag}")));
        let mut inbox = self.inbox();
        if *inbox.numbers.entry(number).or_insert_with(|| key.clone()) != key {
            let taken = Message {
                identifier: SEQUENTIAL_REGISTERED.to_owned(),
                text: SEQUENTIAL_REGISTERED_TEXT.to_owned(),
                detail: String::new(),
                kind: MESSAGE_ERROR.to_owned(),
            };
            return Reception { received: false, messages: vec![taken] };
        }
        inbox.received.insert(key, document.to_vec());
        Reception { received: true, messages: Vec::new() }
    }
}

impl Sri for SimulatedSri {
    fn send(&self, document: &[u8]) -> Result<Reception> {
        let held = Element::parse_bytes(document)?;
        if held.tag != BATCH_ROOT {
            return Ok(self.receive(&held, document));
        }
        let mut keys = Vec::new();
        for item in held.all("comprobantes/comprobante") {
            let inside = item.text();
            let voucher = Element::parse(&inside)?;
            self.receive(&voucher, inside.as_bytes());
            keys.push(voucher.text_at("infoTributaria/claveAcceso"));
        }
        self.inbox().batches.insert(held.text_at("claveAcceso"), keys);
        Ok(Reception { received: true, messages: Vec::new() })
    }

    fn authorize(&self, access_key: &str) -> Result<Option<Authorization>> {
        let Some(document) = self.inbox().received.get(access_key).cloned() else {
            return Ok(None);
        };
        let voucher = Element::parse_bytes(&document)?;
        let environment = Environment::from_sri_code(&voucher.text_at("infoTributaria/ambiente"))
            .unwrap_or(Environment::Test);
        let now = (self.clock)().to_zoned_datetime(clock());
        let mut record = Element::new("autorizacion");
        record.add("estado", AUTHORIZED);
        record.add("numeroAutorizacion", access_key);
        record.add("fechaAutorizacion", now.strftime(INSTANT).to_string());
        record.add("ambiente", environment.sri_name());
        record.push(Element::data("comprobante", String::from_utf8_lossy(&document)));
        record.push(Element::new("mensajes"));
        Ok(Some(Authorization {
            authorized: true,
            authorized_at: Some(now),
            record: record.document()?,
            messages: Vec::new(),
        }))
    }
}
