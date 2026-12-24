use std::borrow::Cow;

use jiff::Timestamp;
use x509_parser::asn1_rs::oid;
use x509_parser::extensions::ParsedExtension;
use x509_parser::prelude::{FromDer, X509Certificate};

use super::asn1::{
    Element, INTEGER, OCTET_STRING, SEQUENCE, SET, context, der, implicit, integer, oid, sequence,
    set_of,
};
use super::keys::{Algorithm, Check, Hash};
use crate::credential::{Identity, unsigned};
use crate::errors::Result;

const SIGNED_DATA: &[u8] = &oid!(raw 1.2.840.113549.1.7.2);
const DATA: &[u8] = &oid!(raw 1.2.840.113549.1.7.1);
const CONTENT_TYPE: &[u8] = &oid!(raw 1.2.840.113549.1.9.3);
const MESSAGE_DIGEST: &[u8] = &oid!(raw 1.2.840.113549.1.9.4);
const SIGNING_TIME: &[u8] = &oid!(raw 1.2.840.113549.1.9.5);
const SIGNING_CERTIFICATE: &[u8] = &oid!(raw 1.2.840.113549.1.9.16.2.12);
const SIGNING_CERTIFICATE_V2: &[u8] = &oid!(raw 1.2.840.113549.1.9.16.2.47);
const TIMESTAMP: &[u8] = &oid!(raw 1.2.840.113549.1.9.16.2.14);

/// Why a signature does not hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It is not what was signed.
    Broken(String),
    /// It is made in a way that is not known here.
    Unknown(String),
}

pub fn broken(reason: &str) -> Fault {
    Fault::Broken(reason.to_owned())
}

pub fn unknown(reason: &str) -> Fault {
    Fault::Unknown(reason.to_owned())
}

fn attribute(kind: &[u8], value: &[u8]) -> Vec<u8> {
    sequence(&[&oid(kind), &der(SET, &[value])])
}

/// A CAdES signature over a digest, apart from the document, with the timestamp asked for it.
pub fn detached(
    identity: &Identity,
    digest: &[u8],
    timestamp: impl FnOnce(&[u8]) -> Result<Option<Vec<u8>>>,
) -> Result<Vec<u8>> {
    let scheme = identity.scheme();
    let (_, certificate) = X509Certificate::from_der(&identity.certificate).map_err(unsigned)?;
    let named = sequence(&[&der(OCTET_STRING, &[&Hash::Sha256.of(&[&identity.certificate])])]);
    let attributes = set_of(
        SET,
        vec![
            attribute(CONTENT_TYPE, &oid(DATA)),
            attribute(MESSAGE_DIGEST, &der(OCTET_STRING, &[digest])),
            attribute(SIGNING_CERTIFICATE_V2, &sequence(&[&sequence(&[&named])])),
        ],
    );
    let signature = identity.sign(&attributes)?;
    let signed = [&[context(0)], &attributes[1..]].concat();
    let unsigned = timestamp(&signature)?
        .map(|token| der(context(1), &[&attribute(TIMESTAMP, &token)]))
        .unwrap_or_default();
    let signer = sequence(&[
        &integer(&[1]),
        &sequence(&[certificate.issuer().as_raw(), &integer(certificate.raw_serial())]),
        &scheme.hash().identifier(),
        &signed,
        &scheme.identifier(),
        &der(OCTET_STRING, &[&signature]),
        &unsigned,
    ]);
    let certificates = [&identity.certificate].into_iter().chain(&identity.issuers);
    let held = sequence(&[
        &integer(&[1]),
        &der(SET, &[&scheme.hash().identifier()]),
        &sequence(&[&oid(DATA)]),
        &set_of(context(0), certificates.cloned().collect()),
        &der(SET, &[&signer]),
    ]);
    Ok(sequence(&[&oid(SIGNED_DATA), &der(context(0), &[&held])]))
}

/// A signature as CMS holds it.
#[derive(Debug)]
pub struct Signed<'a> {
    pub content_type: &'a [u8],
    pub content: Option<Cow<'a, [u8]>>,
    pub certificates: Vec<&'a [u8]>,
    signer: Element<'a>,
    hash: Option<Hash>,
    attributes: Option<Element<'a>>,
    algorithm: Algorithm<'a>,
    signature: Cow<'a, [u8]>,
    beside: Option<Element<'a>>,
}

/// The value an attribute holds, when it appears once and holds one.
fn value<'a>(attributes: Option<Element<'a>>, kind: &[u8]) -> Option<Element<'a>> {
    let mut found = attributes?.children()?.into_iter().filter_map(|held| {
        let held = held.children()?;
        held.first()?.is_oid(kind).then(|| held.get(1)?.children())?
    });
    match (found.next()?.as_slice(), found.next()) {
        ([only], None) => Some(*only),
        _ => None,
    }
}

impl<'a> Signed<'a> {
    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        let outer = Element::read(bytes)?.tagged(SEQUENCE)?.children()?;
        if !outer.first()?.is_oid(SIGNED_DATA) {
            return None;
        }
        let held = outer.get(1)?.children()?.first()?.tagged(SEQUENCE)?.children()?;
        let enclosed = held.get(2)?.tagged(SEQUENCE)?.children()?;
        let content = match enclosed.get(1) {
            Some(wrapped) => Some(wrapped.children()?.first()?.octets()?),
            None => None,
        };
        let certificates = match held.iter().find(|part| part.tag == context(0)) {
            Some(part) => part.children()?,
            None => Vec::new(),
        };
        let signers = held.last()?.tagged(SET)?.children()?;
        let [signer] = signers.as_slice() else { return None };
        let mut parts = signer.tagged(SEQUENCE)?.children()?.into_iter().peekable();
        parts.next()?.tagged(INTEGER)?;
        let named = parts.next()?;
        let digested = Algorithm::read(parts.next()?)?;
        let attributes = parts.next_if(|part| part.tag == context(0));
        let algorithm = Algorithm::read(parts.next()?)?;
        let signature = parts.next()?.octets()?;
        Some(Self {
            content_type: enclosed.first()?.content,
            content,
            certificates: certificates.iter().map(|held| held.raw).collect(),
            signer: named,
            hash: Hash::named(digested.oid),
            attributes,
            algorithm,
            signature,
            beside: parts.next().filter(|part| part.tag == context(1)),
        })
    }

    fn is_signer(&self, certificate: &X509Certificate) -> bool {
        if self.signer.tag == implicit(0) {
            return certificate.iter_extensions().any(|held| {
                matches!(held.parsed_extension(), ParsedExtension::SubjectKeyIdentifier(id)
                    if id.0 == self.signer.content)
            });
        }
        match self.signer.children().as_deref() {
            Some([issuer, serial]) => {
                issuer.raw == certificate.issuer().as_raw()
                    && serial.content == certificate.raw_serial()
            }
            _ => false,
        }
    }

    /// The certificate of the key that signed, in DER.
    pub fn certificate(&self) -> Option<&'a [u8]> {
        self.certificates
            .iter()
            .copied()
            .find(|der| X509Certificate::from_der(der).is_ok_and(|(_, held)| self.is_signer(&held)))
    }

    /// The day and time its signer wrote on it.
    pub fn signing_time(&self) -> Option<Timestamp> {
        value(self.attributes, SIGNING_TIME)?.instant()
    }

    pub fn timestamp(&self) -> Option<&'a [u8]> {
        value(self.beside, TIMESTAMP).map(|token| token.raw)
    }

    pub fn signature(&self) -> &[u8] {
        &self.signature
    }

    /// Whether the certificate is the one the signer named among what it signed.
    fn names(&self, certificate: &[u8]) -> bool {
        let named = |kind| {
            let list = value(self.attributes, kind)?.children()?;
            list.first()?.children()?.first()?.children()
        };
        let held = |parts: Vec<Element>, unsaid: Hash| {
            let hash = match parts.first()?.tagged(SEQUENCE) {
                Some(said) => Hash::named(Algorithm::read(said)?.oid)?,
                None => unsaid,
            };
            let digest = parts.iter().find(|part| part.tag == OCTET_STRING)?;
            Some(digest.content == hash.of(&[certificate]))
        };
        let v2 = named(SIGNING_CERTIFICATE_V2).map(|parts| held(parts, Hash::Sha256));
        let v1 = named(SIGNING_CERTIFICATE).map(|parts| held(parts, Hash::Sha1));
        v2.or(v1).is_none_or(|same| same == Some(true))
    }

    /// The algorithm of a signature that holds over a content, given in parts.
    pub fn verify(&self, content: &[&[u8]]) -> std::result::Result<String, Fault> {
        let certificate =
            self.certificate().ok_or_else(|| unknown("it does not carry its certificate"))?;
        let (_, parsed) = X509Certificate::from_der(certificate)
            .map_err(|_| unknown("its certificate does not read"))?;
        let public = parsed.public_key();
        let check = Check::of(public, &self.algorithm, self.hash)
            .ok_or_else(|| unknown("its algorithm is not one this checks"))?;
        let Some(attributes) = self.attributes else {
            return match check.passes(public, &content.concat(), &self.signature) {
                true => Ok(check.name(self.hash)),
                false => Err(broken("the document is not the one that was signed")),
            };
        };
        let hash = self.hash.ok_or_else(|| unknown("its digest is not one this checks"))?;
        let digest = value(self.attributes, MESSAGE_DIGEST).and_then(|held| held.octets());
        if digest.as_deref() != Some(hash.of(content).as_slice()) {
            return Err(broken("the document is not the one that was signed"));
        }
        if value(self.attributes, CONTENT_TYPE).is_none_or(|kind| kind.content != self.content_type)
        {
            return Err(broken("it signs another kind of content"));
        }
        let children = attributes.children().unwrap_or_default();
        let sorted = set_of(SET, children.iter().map(|held| held.raw.to_vec()).collect());
        let written = der(SET, &[attributes.content]);
        if ![written, sorted].iter().any(|held| check.passes(public, held, &self.signature)) {
            return Err(broken("the signature is not of its certificate's key"));
        }
        if !self.names(certificate) {
            return Err(broken("it names another certificate as its signer's"));
        }
        Ok(check.name(self.hash))
    }
}
