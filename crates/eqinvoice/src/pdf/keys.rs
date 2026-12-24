use aws_lc_rs::signature::{
    ECDSA_P256_SHA1_ASN1, ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA384_ASN1, ECDSA_P256_SHA512_ASN1,
    ECDSA_P384_SHA256_ASN1, ECDSA_P384_SHA384_ASN1, ECDSA_P384_SHA512_ASN1, ECDSA_P521_SHA1_ASN1,
    ECDSA_P521_SHA256_ASN1, ECDSA_P521_SHA384_ASN1, ECDSA_P521_SHA512_ASN1, ED25519,
    RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY, RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY,
    RSA_PKCS1_1024_8192_SHA512_FOR_LEGACY_USE_ONLY, RSA_PKCS1_2048_8192_SHA384,
    RSA_PSS_2048_8192_SHA256, RSA_PSS_2048_8192_SHA384, RSA_PSS_2048_8192_SHA512, RsaPssSaltLength,
    VerificationAlgorithm,
};
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha384, Sha512};
use x509_parser::asn1_rs::oid;
use x509_parser::x509::SubjectPublicKeyInfo;

use super::asn1::{Element, NULL, SEQUENCE, context, der, oid, sequence};
use crate::credential::{Curve, Scheme};

const RSA: &[u8] = &oid!(raw 1.2.840.113549.1.1.1);
const RSA_PSS: &[u8] = &oid!(raw 1.2.840.113549.1.1.10);
const ELLIPTIC: &[u8] = &oid!(raw 1.2.840.10045.2.1);
const EDWARDS: &[u8] = &oid!(raw 1.3.101.112);
const P256: &[u8] = &oid!(raw 1.2.840.10045.3.1.7);
const P384: &[u8] = &oid!(raw 1.3.132.0.34);
const P521: &[u8] = &oid!(raw 1.3.132.0.35);
const UNSAID_SALT: u16 = 20;
/// The name of the digest two documents can be made to share.
pub const WEAK: &str = "SHA-1";

/// How a document or a certificate is digested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

struct HashFacts {
    hash: Hash,
    name: &'static str,
    oid: &'static [u8],
    with_rsa: &'static [u8],
    with_ecdsa: &'static [u8],
}

const HASHES: [HashFacts; 4] = [
    HashFacts {
        hash: Hash::Sha1,
        name: WEAK,
        oid: &oid!(raw 1.3.14.3.2.26),
        with_rsa: &oid!(raw 1.2.840.113549.1.1.5),
        with_ecdsa: &oid!(raw 1.2.840.10045.4.1),
    },
    HashFacts {
        hash: Hash::Sha256,
        name: "SHA-256",
        oid: &oid!(raw 2.16.840.1.101.3.4.2.1),
        with_rsa: &oid!(raw 1.2.840.113549.1.1.11),
        with_ecdsa: &oid!(raw 1.2.840.10045.4.3.2),
    },
    HashFacts {
        hash: Hash::Sha384,
        name: "SHA-384",
        oid: &oid!(raw 2.16.840.1.101.3.4.2.2),
        with_rsa: &oid!(raw 1.2.840.113549.1.1.12),
        with_ecdsa: &oid!(raw 1.2.840.10045.4.3.3),
    },
    HashFacts {
        hash: Hash::Sha512,
        name: "SHA-512",
        oid: &oid!(raw 2.16.840.1.101.3.4.2.3),
        with_rsa: &oid!(raw 1.2.840.113549.1.1.13),
        with_ecdsa: &oid!(raw 1.2.840.10045.4.3.4),
    },
];

impl Hash {
    fn facts(self) -> &'static HashFacts {
        &HASHES[self as usize]
    }

    pub fn named(oid: &[u8]) -> Option<Self> {
        HASHES.iter().find(|held| held.oid == oid).map(|held| held.hash)
    }

    pub fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        fn digested<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            parts.iter().fold(D::new(), |held, part| held.chain_update(part)).finalize().to_vec()
        }
        match self {
            Self::Sha1 => digested::<Sha1>(parts),
            Self::Sha256 => digested::<Sha256>(parts),
            Self::Sha384 => digested::<Sha384>(parts),
            Self::Sha512 => digested::<Sha512>(parts),
        }
    }

    pub fn identifier(self) -> Vec<u8> {
        sequence(&[&oid(self.facts().oid)])
    }
}

impl Scheme {
    pub fn hash(self) -> Hash {
        match self {
            Self::Rsa | Self::Ec(Curve::P256) => Hash::Sha256,
            Self::Ec(Curve::P384) => Hash::Sha384,
            Self::Ec(Curve::P521) => Hash::Sha512,
        }
    }

    pub fn identifier(self) -> Vec<u8> {
        let facts = self.hash().facts();
        match self {
            Self::Rsa => sequence(&[&oid(facts.with_rsa), &der(NULL, &[])]),
            Self::Ec(_) => sequence(&[&oid(facts.with_ecdsa)]),
        }
    }
}

/// An algorithm and its parameters, as a certificate or a signature names it.
#[derive(Clone, Copy, Debug)]
pub struct Algorithm<'a> {
    pub oid: &'a [u8],
    parameters: Option<Element<'a>>,
}

impl<'a> Algorithm<'a> {
    pub fn read(element: Element<'a>) -> Option<Self> {
        let held = element.tagged(SEQUENCE)?.children()?;
        Some(Self { oid: held.first()?.content, parameters: held.get(1).copied() })
    }

    /// The hash and the salt's length RSASSA-PSS names; left unsaid, they are SHA-1 and 20.
    fn padded_with(&self) -> Option<(Hash, u16)> {
        let held = self.parameters?.children()?;
        let said = |number| {
            let part = held.iter().find(|part| part.tag == context(number))?.children()?;
            part.first().copied()
        };
        let hash = match said(0) {
            Some(named) => Hash::named(Self::read(named)?.oid)?,
            None => Hash::Sha1,
        };
        let salt = match said(2).map(|salt| salt.content) {
            None => UNSAID_SALT,
            Some([low]) => u16::from(*low),
            Some([high, low]) => u16::from_be_bytes([*high, *low]),
            Some(_) => return None,
        };
        Some((hash, salt))
    }
}

type Verifier = (Box<dyn VerificationAlgorithm>, &'static str);

fn elliptic(curve: &[u8], hash: Hash) -> Option<Verifier> {
    let verifier = match (curve, hash) {
        (P256, Hash::Sha1) => ECDSA_P256_SHA1_ASN1,
        (P256, Hash::Sha256) => ECDSA_P256_SHA256_ASN1,
        (P256, Hash::Sha384) => ECDSA_P256_SHA384_ASN1,
        (P256, Hash::Sha512) => ECDSA_P256_SHA512_ASN1,
        (P384, Hash::Sha256) => ECDSA_P384_SHA256_ASN1,
        (P384, Hash::Sha384) => ECDSA_P384_SHA384_ASN1,
        (P384, Hash::Sha512) => ECDSA_P384_SHA512_ASN1,
        (P521, Hash::Sha1) => ECDSA_P521_SHA1_ASN1,
        (P521, Hash::Sha256) => ECDSA_P521_SHA256_ASN1,
        (P521, Hash::Sha384) => ECDSA_P521_SHA384_ASN1,
        (P521, Hash::Sha512) => ECDSA_P521_SHA512_ASN1,
        _ => return None,
    };
    let named = match curve {
        P256 => "ECDSA P-256",
        P384 => "ECDSA P-384",
        _ => "ECDSA P-521",
    };
    Some((Box::new(verifier), named))
}

fn padded(hash: Hash, salt: u16) -> Option<Verifier> {
    let verifier = match hash {
        Hash::Sha1 => return None,
        Hash::Sha256 => RSA_PSS_2048_8192_SHA256,
        Hash::Sha384 => RSA_PSS_2048_8192_SHA384,
        Hash::Sha512 => RSA_PSS_2048_8192_SHA512,
    };
    let verifier = verifier.with_pss_salt_length(RsaPssSaltLength::Custom(salt));
    Some((Box::new(verifier), "RSA-PSS"))
}

fn plain(hash: Hash) -> Verifier {
    let verifier = match hash {
        Hash::Sha1 => RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY,
        Hash::Sha256 => RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY,
        Hash::Sha384 => RSA_PKCS1_2048_8192_SHA384,
        Hash::Sha512 => RSA_PKCS1_1024_8192_SHA512_FOR_LEGACY_USE_ONLY,
    };
    (Box::new(verifier), "RSA")
}

/// What one signature is checked with.
pub struct Check {
    verifier: Box<dyn VerificationAlgorithm>,
    pub hash: Hash,
    named: &'static str,
}

impl Check {
    /// The check a key and its algorithm ask for, or None for one that is not known here.
    pub fn of(
        public: &SubjectPublicKeyInfo,
        signed: &Algorithm,
        digest: Option<Hash>,
    ) -> Option<Self> {
        let key = public.algorithm.algorithm.as_bytes();
        let by_rsa = HASHES.iter().find(|held| held.with_rsa == signed.oid);
        let by_ecdsa = HASHES.iter().find(|held| held.with_ecdsa == signed.oid);
        let (hash, salt) = match signed.oid {
            RSA_PSS => signed.padded_with()?,
            RSA | ELLIPTIC | EDWARDS => (digest?, 0),
            _ => (by_rsa.or(by_ecdsa)?.hash, 0),
        };
        let (verifier, named): Verifier = match key {
            RSA | RSA_PSS if signed.oid == RSA_PSS => padded(hash, salt)?,
            RSA if by_ecdsa.is_none() => plain(hash),
            ELLIPTIC if by_rsa.is_none() => {
                let curve = public.algorithm.parameters.as_ref()?.as_bytes();
                elliptic(curve, hash)?
            }
            EDWARDS => (Box::new(ED25519), "Ed25519"),
            _ => return None,
        };
        Some(Self { verifier, hash, named })
    }

    /// Its name with the digest it stands on, the content's own when that is the weak one.
    pub fn name(&self, digest: Option<Hash>) -> String {
        let shown = digest.filter(|digest| *digest == Hash::Sha1).unwrap_or(self.hash);
        format!("{}, {}", self.named, shown.facts().name)
    }

    pub fn passes(&self, public: &SubjectPublicKeyInfo, message: &[u8], signature: &[u8]) -> bool {
        self.verifier.verify_sig(&public.subject_public_key.data, message, signature).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use x509_parser::prelude::{FromDer, X509Certificate};

    use super::*;
    use crate::credential::simulated_credential;

    #[test]
    fn a_weak_digest_is_named_whatever_the_key_signs_with() {
        let credential = simulated_credential("Ana").unwrap();
        let (_, held) = X509Certificate::from_der(credential.certificate()).unwrap();
        let written = Scheme::Rsa.identifier();
        let signed = Algorithm::read(Element::read(&written).unwrap()).unwrap();
        let named = |digest| {
            Check::of(held.public_key(), &signed, Some(digest)).unwrap().name(Some(digest))
        };
        assert_eq!(named(Hash::Sha256), "RSA, SHA-256");
        assert_eq!(named(Hash::Sha1), "RSA, SHA-1");
    }
}
