use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::{Timestamp, ZonedDateTime};
use rsa::PrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use rsa::traits::PublicKeyParts;
use sha1::{Digest, Sha1};

use crate::credential::{Credential, Identity, issued_to, unsigned, usable};
use crate::document::built;
use crate::errors::{Result, invalid};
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
    identity: &Identity,
    at: &ZonedDateTime,
) -> Element {
    let certificate = Element::new("etsi:Cert").holding([
        Element::new("etsi:CertDigest")
            .holding([digest_method(), digest_value(&digest(&identity.certificate))]),
        Element::new("etsi:IssuerSerial").holding([
            Element::leaf("ds:X509IssuerName", &identity.facts.issuer_name),
            Element::leaf("ds:X509SerialNumber", &identity.facts.details.serial),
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

fn key_info(id: &str, identity: &Identity, key: &PrivateKey) -> Element {
    let certificate = STANDARD.encode(&identity.certificate);
    let public = key.to_public_key();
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
    let (identity, key) = credential.for_vouchers()?;
    let voucher_digest = digest(&voucher.canonical(&[]));
    let signature = fresh("Signature");
    let properties_id = fresh(&format!("{signature}-SignedProperties"));
    let certificate_id = fresh("Certificate");
    let reference_id = fresh("Reference-ID-");
    let at = at.to_zoned_datetime(clock());

    let key_info = key_info(&certificate_id, identity, key);
    let properties = signed_properties(&properties_id, &reference_id, identity, &at);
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
    let value = SigningKey::<Sha1>::new(key.clone())
        .try_sign_with_rng(&mut rand::rng(), &signed_info.canonical(&SCOPE))
        .map_err(unsigned)?;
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
