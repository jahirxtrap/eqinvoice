use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey};
use rsa::signature::Verifier;
use rust_decimal::Decimal;

use super::*;
use crate::credential::{SIMULATED_SUBJECT, simulated_credential};
use crate::model::Voucher;
use crate::pricing::price_line;
use crate::record::{read, read_voucher};

const INVOICE: &str = include_str!("../../tests/fixtures/documents/invoice-record.xml");
const UNSIGNED: &[u8] = include_bytes!("../../tests/fixtures/documents/invoice.xml");

fn simulated() -> Credential {
    simulated_credential(SIMULATED_SUBJECT).unwrap()
}

fn invoice() -> (AnyVoucher, Issuer) {
    let issued = read(INVOICE).unwrap();
    (issued.voucher, issued.issuer)
}

fn a_signed_invoice() -> Element {
    let (voucher, issuer) = invoice();
    let document = sign_voucher(&voucher, &issuer, &simulated(), Timestamp::now()).unwrap();
    Element::parse_bytes(&document).unwrap()
}

#[test]
fn every_reference_digests_what_it_names() {
    let tree = Element::parse_bytes(&sign(UNSIGNED, &simulated(), Timestamp::now()).unwrap());
    let tree = tree.unwrap();
    let signature = tree.find("ds:Signature").unwrap();
    let info = signature.find("ds:SignedInfo").unwrap();
    let bare = Element::parse_bytes(UNSIGNED).unwrap();
    let key_info = signature.find("ds:KeyInfo").unwrap();
    let properties = signature.deep("etsi:SignedProperties").unwrap();
    let named = |element: &Element| format!("#{}", element.attribute("Id").unwrap());
    let expected = [
        (named(properties), digest(&properties.canonical(&SCOPE))),
        (named(key_info), digest(&key_info.canonical(&SCOPE))),
        (format!("#{VOUCHER_ID}"), digest(&bare.canonical(&[]))),
    ];
    let references: Vec<_> = info
        .all("ds:Reference")
        .into_iter()
        .map(|held| (held.attribute("URI").unwrap().to_owned(), held.text_at("ds:DigestValue")))
        .collect();
    assert_eq!(references, expected);
}

#[test]
fn the_signature_value_is_the_certificates_key_over_the_signed_info() {
    let tree = a_signed_invoice();
    let signature = tree.find("ds:Signature").unwrap();
    let info = signature.find("ds:SignedInfo").unwrap();
    let value = STANDARD.decode(signature.text_at("ds:SignatureValue")).unwrap();
    let credential = simulated();
    let public = VerifyingKey::<Sha1>::new(credential.for_vouchers().unwrap().1.to_public_key());
    let value = RsaSignature::try_from(value.as_slice()).unwrap();
    public.verify(&info.canonical(&SCOPE), &value).unwrap();
}

#[test]
fn it_uses_the_algorithms_the_sri_asks_for() {
    let tree = a_signed_invoice();
    let algorithm = |tag: &str| {
        let held = tree.find(&format!("ds:Signature/ds:SignedInfo/{tag}")).unwrap();
        held.attribute("Algorithm").unwrap().to_owned()
    };
    assert_eq!(algorithm("ds:SignatureMethod"), RSA_SHA1);
    assert_eq!(algorithm("ds:CanonicalizationMethod"), C14N);
}

#[test]
fn a_voucher_heavier_than_the_sri_takes_is_refused() {
    let (voucher, issuer) = invoice();
    let one = Decimal::ONE;
    let line = price_line("SKU", &"x".repeat(300), one, one, "0", Decimal::ZERO).unwrap();
    let held = voucher.priced().unwrap().clone();
    let heavy = Voucher { lines: vec![line; 700], ..held };
    let refused = sign_voucher(&heavy.into(), &issuer, &simulated(), Timestamp::now());
    assert!(refused.unwrap_err().to_string().contains(&MOST_VOUCHER_BYTES.to_string()));
}

#[test]
fn a_document_signed_on_its_own_reads_back() {
    let document = sign(UNSIGNED, &simulated(), Timestamp::now()).unwrap();
    assert_eq!(read_voucher(&document).unwrap(), read_voucher(UNSIGNED).unwrap());
}
