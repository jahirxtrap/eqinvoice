use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P384_SHA384_ASN1_SIGNING, ECDSA_P521_SHA512_ASN1_SIGNING,
    EcdsaKeyPair, EcdsaSigningAlgorithm,
};
use jiff::Timestamp;
use p12_keystore::error::Error as KeyStoreError;
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use rsa::PrivateKey;
use rsa::pkcs1v15::{Signature, SigningKey};
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{Keypair, RandomizedSigner, SignatureEncoding};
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
use crate::errors::{CredentialProblem, Error, Result, refused};

const KEY_BITS: usize = 2048;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const SIMULATED_DAYS: u32 = 3650;
pub const SIMULATED_SUBJECT: &str = "Simulated SRI signature";

/// A signature that can sign: its keys and the certificates that say whose they are.
#[derive(Clone, Debug, PartialEq)]
pub struct Credential {
    identities: Vec<Identity>,
}

/// A key with its own certificate and those that vouch for it.
#[derive(Clone)]
pub(crate) struct Identity {
    key: Key,
    pub certificate: Vec<u8>,
    pub issuers: Vec<Vec<u8>>,
    pub facts: Facts,
}

#[derive(Clone)]
enum Key {
    Rsa(Box<PrivateKey>),
    Ec(Curve, Arc<EcdsaKeyPair>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Curve {
    P256,
    P384,
    P521,
}

/// What a document's signature is made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scheme {
    Rsa,
    Ec(Curve),
}

impl Curve {
    const ALL: [Self; 3] = [Self::P256, Self::P384, Self::P521];

    fn algorithm(self) -> &'static EcdsaSigningAlgorithm {
        match self {
            Self::P256 => &ECDSA_P256_SHA256_ASN1_SIGNING,
            Self::P384 => &ECDSA_P384_SHA384_ASN1_SIGNING,
            Self::P521 => &ECDSA_P521_SHA512_ASN1_SIGNING,
        }
    }
}

impl Key {
    fn read(pkcs8: &[u8]) -> Option<Self> {
        if let Ok(key) = PrivateKey::from_pkcs8_der(pkcs8) {
            return Some(Self::Rsa(Box::new(key)));
        }
        Curve::ALL.into_iter().find_map(|curve| {
            let pair = EcdsaKeyPair::from_pkcs8(curve.algorithm(), pkcs8).ok()?;
            Some(Self::Ec(curve, Arc::new(pair)))
        })
    }
}

pub(crate) fn unsigned(reason: impl fmt::Display) -> Error {
    refused(CredentialProblem::Unreadable, format!("the key could not sign: {reason}"))
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.certificate == other.certificate
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Identity")
            .field("details", &self.facts.details)
            .finish_non_exhaustive()
    }
}

impl Identity {
    fn new(key: Key, certificate: Vec<u8>, issuers: Vec<Vec<u8>>) -> Option<Self> {
        let facts = Facts::read(&certificate)?;
        Some(Self { key, certificate, issuers, facts })
    }

    fn current(&self, now: Timestamp) -> bool {
        (self.facts.details.valid_from..=self.facts.details.valid_until).contains(&now)
    }

    /// Itself, refused outside the days its certificate is valid.
    fn checked(&self, now: Timestamp) -> Result<&Self> {
        if self.current(now) {
            return Ok(self);
        }
        let held = &self.facts.details;
        Err(refused(
            CredentialProblem::OutOfDate,
            format!(
                "the signature is valid from {} to {}",
                held.valid_from.strftime("%F"),
                held.valid_until.strftime("%F")
            ),
        ))
    }

    pub fn scheme(&self) -> Scheme {
        match &self.key {
            Key::Rsa(_) => Scheme::Rsa,
            Key::Ec(curve, _) => Scheme::Ec(*curve),
        }
    }

    /// A message signed as its scheme says.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        match &self.key {
            Key::Rsa(key) => SigningKey::<Sha256>::new(key.as_ref().clone())
                .try_sign_with_rng(&mut rand::rng(), message)
                .map(|signature| signature.to_vec())
                .map_err(unsigned),
            Key::Ec(_, pair) => pair
                .sign(&SystemRandom::new(), message)
                .map(|signature| signature.as_ref().to_vec())
                .map_err(unsigned),
        }
    }
}

impl Credential {
    fn of(identities: Vec<Identity>) -> Result<Self> {
        let signing = |held: &Identity| held.facts.signs || held.facts.commits;
        let identities: Vec<_> = identities.into_iter().filter(signing).collect();
        if identities.is_empty() {
            return Err(refused(
                CredentialProblem::NotForSigning,
                "the .p12's certificates are not for signing (key usage digitalSignature or \
                 nonRepudiation)",
            ));
        }
        Ok(Self { identities })
    }

    fn main(&self) -> &Identity {
        self.for_vouchers().map_or(&self.identities[0], |(held, _)| held)
    }

    /// The certificate, in DER.
    pub fn certificate(&self) -> &[u8] {
        &self.main().certificate
    }

    /// The signature as a person reads it, whether or not it is still valid.
    pub fn details(&self) -> &SignatureDetails {
        &self.main().facts.details
    }

    /// The first RSA key whose certificate is for digital signature, as the SRI asks.
    pub(crate) fn for_vouchers(&self) -> Result<(&Identity, &PrivateKey)> {
        let mut signing = self.identities.iter().filter(|held| held.facts.signs).peekable();
        let reason = match signing.peek() {
            Some(_) => "a voucher is signed with an RSA key, and the .p12's is of another kind",
            None => {
                "the .p12's certificates are not for digital signature (key usage digitalSignature)"
            }
        };
        signing
            .find_map(|held| match &held.key {
                Key::Rsa(key) => Some((held, key.as_ref())),
                Key::Ec(..) => None,
            })
            .ok_or_else(|| refused(CredentialProblem::NotForSigning, reason))
    }

    /// The key that signs documents that day: before any other, one that commits to their content.
    pub(crate) fn for_documents(&self, now: Timestamp) -> Result<&Identity> {
        let fit = |held: &&Identity| (held.current(now), held.facts.commits);
        self.identities.iter().rev().max_by_key(fit).unwrap_or(self.main()).checked(now)
    }
}

/// The .p12's keys whose certificates sign, past any key that only enciphers.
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
    let held: Vec<Identity> = store
        .entries()
        .filter_map(|(_, entry)| match entry {
            KeyStoreEntry::PrivateKeyChain(chain) => {
                let mut chained = chain.certs().iter().map(|held| held.as_der().to_vec());
                Identity::new(Key::read(chain.key().as_der())?, chained.next()?, chained.collect())
            }
            _ => None,
        })
        .collect();
    if held.is_empty() {
        let reason = "the .p12 holds no RSA or elliptic curve key with its own certificate";
        return Err(unreadable(reason.to_owned()));
    }
    Credential::of(held)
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
    let identity = Identity::new(Key::Rsa(Box::new(key)), certificate.to_der()?, Vec::new())
        .ok_or("it does not read back")?;
    Ok(Credential::of(vec![identity])?)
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
    credential.main().checked(now).map(|_| credential)
}

/// Refused if it signs no vouchers or names other RUCs; naming none, the SRI judges it.
pub fn issued_to<'a>(credential: &'a Credential, ruc: &str) -> Result<&'a Credential> {
    let named = &credential.for_vouchers()?.0.facts.details.rucs;
    if named.is_empty() || named.iter().any(|held| held == ruc) {
        return Ok(credential);
    }
    Err(refused(
        CredentialProblem::NotTheIssuers,
        format!("the signature belongs to {}, not to the issuer {ruc}", named.join(", ")),
    ))
}

#[cfg(test)]
mod tests;
