use std::path::Path;

use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey};
use rsa::signature::Verifier;
use rust_decimal::Decimal;
use x509_cert::der::asn1::{OctetString, PrintableStringRef};
use x509_cert::der::{Decode, EncodePem, pem::LineEnding};

use super::*;
use crate::model::Voucher;
use crate::pricing::price_line;
use crate::record::{read, read_voucher};

const INVOICE: &str = include_str!("../../tests/fixtures/documents/invoice-record.xml");
const UNSIGNED: &[u8] = include_bytes!("../../tests/fixtures/documents/invoice.xml");
const TWO_KEYS: &str = "tests/fixtures/two-keys.p12";
const TWO_KEYS_PASSWORD: &str = "fixture-password";
const OTHER_RUC: &str = "1790099887001";
const RUC_FIELD: &str = "1.3.6.1.4.1.37947.3.11";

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

/// A signature whose certificate names a RUC in its subject, in its entity's field or not.
fn naming(subject: &str, field: Option<&str>) -> Credential {
    let extensions = field
        .map(|ruc| Extension {
            extn_id: RUC_FIELD.parse().unwrap(),
            critical: false,
            extn_value: OctetString::new(PrintableStringRef::new(ruc).unwrap().to_der().unwrap())
                .unwrap(),
        })
        .into_iter()
        .collect();
    let name = Name::from_str(subject).unwrap();
    let profile = SelfSigned { issuer: name.clone(), subject: name, extensions };
    self_signed(simulated().key, profile, SIMULATED_DAYS).unwrap()
}

fn problem<T: fmt::Debug>(refused: Result<T>) -> CredentialProblem {
    match refused.unwrap_err() {
        crate::errors::Error::CredentialRefused { problem, .. } => problem,
        other => panic!("{other}"),
    }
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
    let public = VerifyingKey::<Sha1>::new(simulated().key.to_public_key());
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
fn a_p12_with_a_key_to_encipher_first_signs_with_the_key_that_signs() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(TWO_KEYS);
    let opened = read_credential(&path, TWO_KEYS_PASSWORD).unwrap();
    assert!(opened.facts.signs);
    let certificate = x509_cert::Certificate::from_der(opened.certificate()).unwrap();
    let public = certificate.tbs_certificate().subject_public_key_info();
    let own = SubjectPublicKeyInfo::from_key(&opened.key.to_public_key()).unwrap();
    let pem = |held: &SubjectPublicKeyInfo<_, _>| held.to_pem(LineEnding::LF).unwrap();
    assert_eq!(pem(public), pem(&own));
    usable(&opened, Timestamp::now()).unwrap();
}

#[test]
fn a_wrong_password_or_a_missing_file_say_which_it_was() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(TWO_KEYS);
    for (opened, reason) in [
        (read_credential(&path, "otra"), "its password is wrong"),
        (load_credential(b"no .p12", ""), "the file is no .p12"),
        (load_credential(b"", ""), "the file is no .p12"),
    ] {
        let said = opened.as_ref().unwrap_err().to_string();
        assert_eq!(said, format!("the .p12 signature could not be opened: {reason}"));
        assert_eq!(problem(opened), CredentialProblem::Unreadable);
    }
    let nowhere = path.with_file_name("nadie.p12");
    assert_eq!(problem(read_credential(&nowhere, "")), CredentialProblem::Missing);
}

#[test]
fn a_signature_out_of_date_signs_nothing() {
    let (voucher, issuer) = invoice();
    let later = Timestamp::now() + DAY * (SIMULATED_DAYS + 1);
    let refused = sign_voucher(&voucher, &issuer, &simulated(), later);
    assert_eq!(problem(refused), CredentialProblem::OutOfDate);
}

#[test]
fn it_reads_whom_the_signature_names_by_common_name() {
    let credential = simulated();
    let held = credential.details();
    assert_eq!(
        (held.subject.as_str(), held.issuer.as_str()),
        (SIMULATED_SUBJECT, SIMULATED_SUBJECT)
    );
    assert!((held.valid_from..held.valid_until).contains(&Timestamp::now()));
    assert!(held.rucs.is_empty());
}

#[test]
fn the_signature_names_its_rucs_by_organization_identifier_or_its_entitys_field() {
    let by_identifier = naming("2.5.4.97=VATEC-1790011223001", None);
    assert_eq!(by_identifier.details().rucs, ["1790011223001"]);
    let by_field = naming("CN=Otra", Some(OTHER_RUC));
    assert_eq!(by_field.details().rucs, [OTHER_RUC]);
}

#[test]
fn a_signature_of_another_ruc_signs_nothing_and_one_naming_none_is_left_to_the_sri() {
    let (voucher, issuer) = invoice();
    let others = naming("CN=Otra", Some(OTHER_RUC));
    let refused = sign_voucher(&voucher, &issuer, &others, Timestamp::now());
    assert_eq!(problem(refused), CredentialProblem::NotTheIssuers);
    issued_to(&naming("CN=Propia", Some(&issuer.ruc)), &issuer.ruc).unwrap();
    issued_to(&simulated(), &issuer.ruc).unwrap();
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
