use std::fmt;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use percent_encoding::percent_decode_str;
use ureq::http::Uri;
use x509_parser::asn1_rs::oid;
use x509_parser::prelude::{FromDer, X509Certificate};

use super::asn1::{
    Element, GENERALIZED_TIME, INTEGER, OCTET_STRING, SEQUENCE, der, integer, sequence, yes,
};
use super::cms::{Fault, Signed, broken, unknown};
use super::keys::{Algorithm, Hash, WEAK};
use crate::errors::{Error, Result, unstamped};
use crate::http::{TIMEOUT, agent, read};

const TOKEN_INFO: &[u8] = &oid!(raw 1.2.840.113549.1.9.16.1.4);
const GRANTED: [u8; 2] = [0, 1];
const NONCE_BYTES: usize = 8;
const QUERY_TYPE: &str = "application/timestamp-query";
const REPLY_TYPE: &str = "application/timestamp-reply";

/// A timestamping authority (RFC 3161), whose address carries its user and password if it has any.
#[derive(Clone, PartialEq, Eq)]
pub struct TimestampAuthority {
    address: String,
    host: String,
    authorization: Option<String>,
    timeout: Duration,
}

impl fmt::Debug for TimestampAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimestampAuthority")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// What a timestamp proves: when, and the certificates of the authority that says it.
#[derive(Debug)]
pub struct Token<'a> {
    pub at: Timestamp,
    pub certificate: &'a [u8],
    pub certificates: Vec<&'a [u8]>,
    pub algorithm: String,
    /// Whether what it stamps is digested with SHA-1.
    pub weak: bool,
    nonce: Option<Vec<u8>>,
}

/// The token's instant and signer, once it holds and is of that content.
pub fn read_token<'a>(token: &'a [u8], content: &[&[u8]]) -> std::result::Result<Token<'a>, Fault> {
    let unreadable = || unknown("its timestamp does not read");
    let signed = Signed::read(token).ok_or_else(unreadable)?;
    let info = signed.content.as_deref().filter(|_| signed.content_type == TOKEN_INFO);
    let info = info.ok_or_else(unreadable)?;
    let held = Element::read(info).and_then(|held| held.tagged(SEQUENCE)?.children());
    let held = held.ok_or_else(unreadable)?;
    let imprint = held.get(2).and_then(Element::children).ok_or_else(unreadable)?;
    let [named, digest] = imprint.as_slice() else { return Err(unreadable()) };
    let hash = Algorithm::read(*named)
        .and_then(|named| Hash::named(named.oid))
        .ok_or_else(|| unknown("its timestamp's digest is not one this checks"))?;
    if digest.content != hash.of(content) {
        return Err(broken("the timestamp is of something else"));
    }
    let algorithm = signed.verify(&[info])?;
    let certificate = signed.certificate().ok_or_else(unreadable)?;
    let stamps = X509Certificate::from_der(certificate).is_ok_and(|(_, held)| {
        matches!(held.extended_key_usage(), Ok(Some(usage)) if usage.value.time_stamping)
    });
    if !stamps {
        return Err(broken("the timestamp's certificate is not a timestamping authority's"));
    }
    let at = held.get(4).and_then(|at| at.tagged(GENERALIZED_TIME)?.instant());
    let nonce = held.iter().skip(5).find(|part| part.tag == INTEGER);
    Ok(Token {
        at: at.ok_or_else(unreadable)?,
        certificate,
        certificates: signed.certificates.clone(),
        weak: hash == Hash::Sha1 || algorithm.contains(WEAK),
        algorithm,
        nonce: nonce.map(|nonce| nonce.raw.to_vec()),
    })
}

impl TimestampAuthority {
    pub fn new(address: &str) -> Result<Self> {
        Self::with_timeout(address, TIMEOUT)
    }

    /// One whose every wait lasts at most the timeout.
    pub fn with_timeout(address: &str, timeout: Duration) -> Result<Self> {
        let invalid = || unstamped("a timestamping authority's address starts with http or https");
        let uri: Uri = address.trim().parse().map_err(|_| invalid())?;
        let scheme = uri.scheme_str().filter(|scheme| ["http", "https"].contains(scheme));
        let (scheme, authority) = scheme.zip(uri.authority()).ok_or_else(invalid)?;
        let (login, host) = match authority.as_str().rsplit_once('@') {
            Some((login, host)) => (Some(login), host.to_owned()),
            None => (None, authority.as_str().to_owned()),
        };
        let path = uri.path_and_query().map_or("/", |path| path.as_str());
        let authorization = login.map(|login| {
            let login: Vec<u8> = percent_decode_str(login).collect();
            format!("Basic {}", STANDARD.encode(login))
        });
        Ok(Self { address: format!("{scheme}://{host}{path}"), host, authorization, timeout })
    }

    fn failed(&self, reason: impl fmt::Display) -> Error {
        unstamped(format!("{} gave no timestamp: {reason}", self.host))
    }

    fn asked(&self, query: &[u8]) -> Result<Vec<u8>> {
        let request = agent(self.timeout)
            .post(&self.address)
            .header("Content-Type", QUERY_TYPE)
            .header("Accept", REPLY_TYPE);
        let request = match &self.authorization {
            Some(login) => request.header("Authorization", login),
            None => request,
        };
        let answer = read(request.send(query)).map_err(|broken| self.failed(broken))?;
        match answer.status {
            200 => Ok(answer.body),
            status => Err(self.failed(format!("it answered {status}"))),
        }
    }

    /// A token of when the content existed, checked before it is handed over.
    pub(crate) fn stamp(&self, content: &[u8]) -> Result<Vec<u8>> {
        let hash = Hash::Sha256;
        let nonce = integer(&rand::random::<[u8; NONCE_BYTES]>());
        let imprint = sequence(&[&hash.identifier(), &der(OCTET_STRING, &[&hash.of(&[content])])]);
        let query = sequence(&[&integer(&[1]), &imprint, &nonce, &yes()]);
        let answer = self.asked(&query)?;
        let unreadable = || self.failed("its answer does not read");
        let held = Element::read(&answer).and_then(|held| held.tagged(SEQUENCE)?.children());
        let held = held.ok_or_else(unreadable)?;
        let status = held.first().and_then(Element::children).ok_or_else(unreadable)?;
        let granted = status.first().and_then(|status| status.content.first());
        if !granted.is_some_and(|status| GRANTED.contains(status)) {
            return Err(self.failed("it refused the request"));
        }
        let token = held.get(1).ok_or_else(unreadable)?.raw;
        match read_token(token, &[content]) {
            Ok(read) if read.nonce.as_ref() != Some(&nonce) => {
                Err(self.failed("it answered another request"))
            }
            Ok(read) if read.weak => Err(self.failed("it signs with SHA-1, no longer safe")),
            Ok(_) => Ok(token.to_vec()),
            Err(Fault::Broken(reason) | Fault::Unknown(reason)) => Err(self.failed(reason)),
        }
    }
}
