use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::{Timestamp, ZonedDateTime};
use p12_keystore::error::Error as KeyStoreError;
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use rsa::PrivateKey;
use rsa::pkcs1v15::{Signature, SigningKey};
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{Keypair, RandomizedSigner, SignatureEncoding};
use rsa::traits::PublicKeyParts;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use x509_cert::builder::profile::BuilderProfile;
use x509_cert::builder::{Builder, CertificateBuilder};
use x509_cert::certificate::TbsCertificate;
use x509_cert::der::Encode;
use x509_cert::ext::Extension;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::{SubjectPublicKeyInfo, SubjectPublicKeyInfoRef};
use x509_cert::time::Validity;

use crate::certificate::{Facts, SignatureDetails};
use crate::document::built;
use crate::errors::{CredentialProblem, Result, invalid, refused};
use crate::model::{AnyVoucher, Issuer};
use crate::protocol::{MOST_VOUCHER_BYTES, VOUCHER_ID, clock};
use crate::schema::validate;
use crate::xml::Element;

const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const ETSI: &str = "http://uri.etsi.org/01903/v1.3.2#";
const SCOPE: [(&str, &str); 2] = [("ds", DS), ("etsi", ETSI)];
const C14N: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315";
const RSA_SHA1: &str = "http://www.w3.org/2000/09/xmldsig#rsa-sha1";
const SHA1: &str = "http://www.w3.org/2000/09/xmldsig#sha1";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";
const SIGNED_PROPERTIES: &str = "http://uri.etsi.org/01903#SignedProperties";
const OBJECT_DESCRIPTION: &str = "contenido comprobante";
const OBJECT_MIME: &str = "text/xml";
const INSTANT: &str = "%Y-%m-%dT%H:%M:%S%:z";
const LARGEST_ID: u32 = 1_000_000;
const KEY_BITS: usize = 2048;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const SIMULATED_DAYS: u32 = 3650;
pub const SIMULATED_SUBJECT: &str = "Simulated SRI signature";

/// A signature that can sign: its key and the certificate that says whose it is.
#[derive(Clone, PartialEq)]
pub struct Credential {
    key: PrivateKey,
    certificate: Vec<u8>,
    facts: Facts,
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credential")
            .field("details", self.details())
            .finish_non_exhaustive()
    }
}

impl Credential {
    fn new(key: PrivateKey, certificate: Vec<u8>) -> Option<Self> {
        let facts = Facts::read(&certificate)?;
        Some(Self { key, certificate, facts })
    }

    /// The certificate, in DER.
    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    /// The signature as a person reads it, whether or not it is still valid.
    pub fn details(&self) -> &SignatureDetails {
        &self.facts.details
    }
}

/// The .p12's key whose certificate signs, past any key that only enciphers.
pub fn load_credential(data: &[u8], password: &str) -> Result<Credential> {
    let unreadable = |reason: String| refused(CredentialProblem::Unreadable, reason);
    let store =
        KeyStore::from_pkcs12(data, password, Pkcs12ImportPolicy::Relaxed).map_err(|broken| {
            let reason = match broken {
                KeyStoreError::MacError(_) | KeyStoreError::UnpadError => {
                    "its password is wrong".to_owned()
                }
                KeyStoreError::DerError(_) | KeyStoreError::InvalidVersion => {
                    "the file is no .p12".to_owned()
                }
                other => other.to_string(),
            };
            unreadable(format!("the .p12 signature could not be opened: {reason}"))
        })?;
    let mut held: Vec<Credential> = store
        .entries()
        .filter_map(|(_, entry)| match entry {
            KeyStoreEntry::PrivateKeyChain(chain) => {
                let key = PrivateKey::from_pkcs8_der(chain.key().as_der()).ok()?;
                Credential::new(key, chain.certs().first()?.as_der().to_vec())
            }
            _ => None,
        })
        .collect();
    if held.is_empty() {
        let reason = "the .p12 holds no RSA key with its own certificate";
        return Err(unreadable(reason.to_owned()));
    }
    let signing = held.iter().position(|credential| credential.facts.signs).ok_or_else(|| {
        refused(
            CredentialProblem::NotForSigning,
            "the .p12's certificates are not for digital signature (key usage digitalSignature)",
        )
    })?;
    Ok(held.swap_remove(signing))
}

pub fn read_credential(path: &Path, password: &str) -> Result<Credential> {
    let data = fs::read(path).map_err(|missing| {
        refused(
            CredentialProblem::Missing,
            format!("the .p12 signature could not be read: {}: {missing}", path.display()),
        )
    })?;
    load_credential(&data, password)
}

struct SelfSigned {
    issuer: Name,
    subject: Name,
    extensions: Vec<Extension>,
}

impl BuilderProfile for SelfSigned {
    fn get_issuer(&self, _: &Name) -> Name {
        self.issuer.clone()
    }

    fn get_subject(&self) -> Name {
        self.subject.clone()
    }

    fn build_extensions(
        &self,
        _: SubjectPublicKeyInfoRef<'_>,
        _: SubjectPublicKeyInfoRef<'_>,
        _: &TbsCertificate,
    ) -> x509_cert::builder::Result<Vec<Extension>> {
        Ok(self.extensions.clone())
    }
}

type Simulated<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn self_signed(key: PrivateKey, profile: SelfSigned, days: u32) -> Simulated<Credential> {
    let signer = SigningKey::<Sha256>::new(key.clone());
    let now = SystemTime::now();
    let validity = Validity::new((now - DAY).try_into()?, (now + DAY * days).try_into()?);
    let public = SubjectPublicKeyInfo::from_key(&signer.verifying_key())?;
    let serial = SerialNumber::from(rand::random::<u64>() >> 1);
    let certificate = CertificateBuilder::new(profile, serial, validity, public)?
        .build::<_, Signature>(&signer)?;
    Credential::new(key, certificate.to_der()?).ok_or_else(|| "it does not read back".into())
}

fn simulate(subject: &str) -> Simulated<Credential> {
    let key = PrivateKey::new(&mut rand::rng(), KEY_BITS)?;
    let escaped = subject.replace('\\', "\\\\").replace(',', "\\,").replace('+', "\\+");
    let name = Name::from_str(&format!("CN={escaped}"))?;
    let profile = SelfSigned { issuer: name.clone(), subject: name, extensions: Vec::new() };
    self_signed(key, profile, SIMULATED_DAYS)
}

/// A self-signed signature for development and tests; the SRI itself would refuse it.
pub fn simulated_credential(subject: &str) -> Result<Credential> {
    static SIMULATED: LazyLock<Mutex<HashMap<String, Credential>>> = LazyLock::new(Mutex::default);
    let mut held = SIMULATED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = held.get(subject) {
        return Ok(found.clone());
    }
    let simulated = simulate(subject).map_err(|broken| {
        refused(CredentialProblem::Unreadable, format!("no signature for '{subject}': {broken}"))
    })?;
    Ok(held.entry(subject.to_owned()).or_insert(simulated).clone())
}

/// The signature, refused outside the days its certificate is valid.
pub fn usable(credential: &Credential, now: Timestamp) -> Result<&Credential> {
    let held = credential.details();
    if (held.valid_from..=held.valid_until).contains(&now) {
        return Ok(credential);
    }
    Err(refused(
        CredentialProblem::OutOfDate,
        format!(
            "the signature is valid from {} to {}",
            held.valid_from.strftime("%F"),
            held.valid_until.strftime("%F")
        ),
    ))
}

/// Refused if it names RUCs and not the issuer's; naming none, the SRI judges it.
pub fn issued_to<'a>(credential: &'a Credential, ruc: &str) -> Result<&'a Credential> {
    let named = &credential.details().rucs;
    if named.is_empty() || named.iter().any(|held| held == ruc) {
        return Ok(credential);
    }
    Err(refused(
        CredentialProblem::NotTheIssuers,
        format!("the signature belongs to {}, not to the issuer {ruc}", named.join(", ")),
    ))
}

fn digest(data: &[u8]) -> String {
    STANDARD.encode(Sha1::digest(data))
}

fn digest_method() -> Element {
    Element::new("ds:DigestMethod").with("Algorithm", SHA1)
}

fn digest_value(value: &str) -> Element {
    Element::leaf("ds:DigestValue", value)
}

fn algorithm(tag: &str, uri: &str) -> Element {
    Element::new(tag).with("Algorithm", uri)
}

fn fresh(name: &str) -> String {
    format!("{name}{}", rand::random_range(0..LARGEST_ID))
}

fn signed_properties(
    id: &str,
    voucher_reference: &str,
    credential: &Credential,
    at: &ZonedDateTime,
) -> Element {
    let certificate = Element::new("etsi:Cert").holding([
        Element::new("etsi:CertDigest")
            .holding([digest_method(), digest_value(&digest(&credential.certificate))]),
        Element::new("etsi:IssuerSerial").holding([
            Element::leaf("ds:X509IssuerName", &credential.facts.issuer_name),
            Element::leaf("ds:X509SerialNumber", &credential.details().serial),
        ]),
    ]);
    Element::new("etsi:SignedProperties").with("Id", id).holding([
        Element::new("etsi:SignedSignatureProperties").holding([
            Element::leaf("etsi:SigningTime", at.strftime(INSTANT).to_string()),
            Element::new("etsi:SigningCertificate").holding([certificate]),
        ]),
        Element::new("etsi:SignedDataObjectProperties").holding([Element::new(
            "etsi:DataObjectFormat",
        )
        .with("ObjectReference", format!("#{voucher_reference}"))
        .holding([
            Element::leaf("etsi:Description", OBJECT_DESCRIPTION),
            Element::leaf("etsi:MimeType", OBJECT_MIME),
        ])]),
    ])
}

fn key_info(id: &str, credential: &Credential) -> Element {
    let certificate = STANDARD.encode(&credential.certificate);
    let public = credential.key.to_public_key();
    Element::new("ds:KeyInfo").with("Id", id).holding([
        Element::new("ds:X509Data").holding([Element::leaf("ds:X509Certificate", certificate)]),
        Element::new("ds:KeyValue").holding([Element::new("ds:RSAKeyValue").holding([
            Element::leaf("ds:Modulus", STANDARD.encode(public.n_bytes())),
            Element::leaf("ds:Exponent", STANDARD.encode(public.e_bytes())),
        ])]),
    ])
}

fn signed_info(references: [Element; 3]) -> Element {
    Element::new("ds:SignedInfo")
        .with("Id", fresh("Signature-SignedInfo"))
        .holding([
            algorithm("ds:CanonicalizationMethod", C14N),
            algorithm("ds:SignatureMethod", RSA_SHA1),
        ])
        .holding(references)
}

/// The document with its XAdES-BES signature inside.
fn signed(mut voucher: Element, credential: &Credential, at: Timestamp) -> Result<Vec<u8>> {
    let voucher_digest = digest(&voucher.canonical(&[]));
    let signature = fresh("Signature");
    let properties_id = fresh(&format!("{signature}-SignedProperties"));
    let certificate_id = fresh("Certificate");
    let reference_id = fresh("Reference-ID-");
    let at = at.to_zoned_datetime(clock());

    let key_info = key_info(&certificate_id, credential);
    let properties = signed_properties(&properties_id, &reference_id, credential, &at);
    let signed_info = signed_info([
        Element::new("ds:Reference")
            .with("Id", fresh("SignedPropertiesID"))
            .with("Type", SIGNED_PROPERTIES)
            .with("URI", format!("#{properties_id}"))
            .holding([digest_method(), digest_value(&digest(&properties.canonical(&SCOPE)))]),
        Element::new("ds:Reference")
            .with("URI", format!("#{certificate_id}"))
            .holding([digest_method(), digest_value(&digest(&key_info.canonical(&SCOPE)))]),
        Element::new("ds:Reference")
            .with("Id", reference_id)
            .with("URI", format!("#{VOUCHER_ID}"))
            .holding([
                Element::new("ds:Transforms").holding([algorithm("ds:Transform", ENVELOPED)]),
                digest_method(),
                digest_value(&voucher_digest),
            ]),
    ]);
    let value = SigningKey::<Sha1>::new(credential.key.clone())
        .try_sign_with_rng(&mut rand::rng(), &signed_info.canonical(&SCOPE))
        .map_err(|broken| {
            refused(CredentialProblem::Unreadable, format!("the key could not sign: {broken}"))
        })?;
    voucher.push(
        Element::new("ds:Signature")
            .with("xmlns:ds", DS)
            .with("xmlns:etsi", ETSI)
            .with("Id", &signature)
            .holding([
                signed_info,
                Element::leaf("ds:SignatureValue", STANDARD.encode(value.to_bytes()))
                    .with("Id", fresh("SignatureValue")),
                key_info,
                Element::new("ds:Object")
                    .with("Id", fresh(&format!("{signature}-Object")))
                    .holding([Element::new("etsi:QualifyingProperties")
                        .with("Target", format!("#{signature}"))
                        .holding([properties])]),
            ]),
    );
    Ok(voucher.document()?.into_bytes())
}

/// An unsigned document signed as the SRI asks, its root being the element named comprobante.
pub fn sign(document: &[u8], credential: &Credential, at: Timestamp) -> Result<Vec<u8>> {
    signed(Element::parse_bytes(document)?, credential, at)
}

/// The voucher built, signed and checked against the SRI's schema, ready to send.
pub fn sign_voucher(
    voucher: &AnyVoucher,
    issuer: &Issuer,
    credential: &Credential,
    now: Timestamp,
) -> Result<Vec<u8>> {
    let credential = issued_to(usable(credential, now)?, &issuer.ruc)?;
    let document = signed(built(voucher, issuer)?, credential, now)?;
    validate(voucher.kind(), &document)?;
    if document.len() > MOST_VOUCHER_BYTES {
        return Err(invalid(format!(
            "A voucher weighs at most {MOST_VOUCHER_BYTES} bytes, not {}",
            document.len()
        )));
    }
    Ok(document)
}

#[cfg(test)]
mod tests;
