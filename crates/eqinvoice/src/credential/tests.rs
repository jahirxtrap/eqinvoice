use std::path::PathBuf;

use jiff::ToSpan;
use p12_keystore::{Certificate, PrivateKey as StoredKey, PrivateKeyChain};
use x509_cert::der::asn1::{OctetString, PrintableStringRef};
use x509_cert::der::{Decode, EncodePem, pem::LineEnding};

use super::*;
use crate::certificate::{IdentificationKind, Signer};
use crate::model::Issuer;
use crate::record::read;
use crate::signature::sign_voucher;

const INVOICE: &str = include_str!("../../tests/fixtures/documents/invoice-record.xml");
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const PASSWORD: &str = "fixture-password";
const OTHER_RUC: &str = "1790099887001";
const RUC_FIELD: &str = "1.3.6.1.4.1.37947.3.11";
const CEDULA_FIELD: &str = "1.3.6.1.4.1.37947.3.1";

fn fixture(name: &str) -> PathBuf {
    Path::new(FIXTURES).join(name)
}

fn opened(name: &str) -> Credential {
    read_credential(&fixture(name), PASSWORD).unwrap()
}

fn simulated() -> Credential {
    simulated_credential(SIMULATED_SUBJECT).unwrap()
}

fn an_issuer() -> Issuer {
    read(INVOICE).unwrap().issuer
}

/// A signature whose certificate says that issuer, that subject and those fields of its entity.
fn certified(issuer: &str, subject: &str, fields: &[(&str, &str)]) -> Credential {
    let extensions = fields
        .iter()
        .map(|(oid, held)| Extension {
            extn_id: oid.parse().unwrap(),
            critical: false,
            extn_value: OctetString::new(PrintableStringRef::new(held).unwrap().to_der().unwrap())
                .unwrap(),
        })
        .collect();
    let [issuer, subject] = [issuer, subject].map(|name| Name::from_str(name).unwrap());
    let key = simulated().for_vouchers().unwrap().1.clone();
    self_signed(key, SelfSigned { issuer, subject, extensions }, SIMULATED_DAYS).unwrap()
}

/// A signature whose certificate names a RUC in its subject, in its entity's field or not.
fn naming(subject: &str, field: Option<&str>) -> Credential {
    let fields: Vec<_> = field.map(|ruc| (RUC_FIELD, ruc)).into_iter().collect();
    certified(subject, subject, &fields)
}

fn signer(credential: &Credential) -> Signer {
    let now = Timestamp::now();
    Signer::read(&credential.for_documents(now).unwrap().certificate).unwrap()
}

/// One .p12 with every key of others, as a card that authenticates and signs is backed up.
fn joined(names: &[&str]) -> Vec<u8> {
    let mut store = KeyStore::new();
    for name in names {
        let data = fs::read(fixture(name)).unwrap();
        let held = KeyStore::from_pkcs12(&data, PASSWORD, Pkcs12ImportPolicy::Strict).unwrap();
        let (_, chain) = held.private_key_chain().unwrap();
        let key = StoredKey::from_der(chain.key().as_der()).unwrap();
        let certificates =
            chain.certs().iter().map(|held| Certificate::from_der(held.as_der()).unwrap());
        let entry = PrivateKeyChain::new(name.as_bytes(), key, certificates);
        store.add_entry(name, KeyStoreEntry::PrivateKeyChain(entry));
    }
    store.writer(PASSWORD).write().unwrap()
}

fn problem<T: fmt::Debug>(refused: Result<T>) -> CredentialProblem {
    match refused.unwrap_err() {
        Error::CredentialRefused { problem, .. } => problem,
        other => panic!("{other}"),
    }
}

#[test]
fn a_p12_with_a_key_to_encipher_first_signs_with_the_key_that_signs() {
    let opened = opened("two-keys.p12");
    let (identity, key) = opened.for_vouchers().unwrap();
    assert!(identity.facts.signs);
    let certificate = x509_cert::Certificate::from_der(opened.certificate()).unwrap();
    let public = certificate.tbs_certificate().subject_public_key_info();
    let own = SubjectPublicKeyInfo::from_key(&key.to_public_key()).unwrap();
    let pem = |held: &SubjectPublicKeyInfo<_, _>| held.to_pem(LineEnding::LF).unwrap();
    assert_eq!(pem(public), pem(&own));
    usable(&opened, Timestamp::now()).unwrap();
    assert_eq!(opened.for_documents(Timestamp::now()).unwrap(), identity);
}

#[test]
fn a_document_is_signed_with_the_key_that_commits_before_the_one_that_authenticates() {
    for names in
        [["pdf/authentication.p12", "pdf/p256.p12"], ["pdf/p256.p12", "pdf/authentication.p12"]]
    {
        let held = load_credential(&joined(&names), PASSWORD).unwrap();
        let signing = held.for_documents(Timestamp::now()).unwrap();
        assert_eq!(signing.facts.details.subject, "Мария Иванова");
        assert_eq!(signing.issuers.len(), 2);
    }
    let alone = opened("pdf/authentication.p12");
    assert!(!alone.for_documents(Timestamp::now()).unwrap().facts.commits);
}

#[test]
fn an_elliptic_curve_key_signs_documents_and_no_vouchers() {
    let issuer = an_issuer();
    let voucher = read(INVOICE).unwrap().voucher;
    for (name, curve) in [("p256", Curve::P256), ("p384", Curve::P384), ("p521", Curve::P521)] {
        let held = opened(&format!("pdf/{name}.p12"));
        let identity = held.for_documents(Timestamp::now()).unwrap();
        assert_eq!(identity.scheme(), Scheme::Ec(curve));
        assert!(!identity.sign(b"a message").unwrap().is_empty());
        let refused = sign_voucher(&voucher, &issuer, &held, Timestamp::now());
        assert_eq!(problem(refused), CredentialProblem::NotForSigning);
        assert_eq!(problem(issued_to(&held, &issuer.ruc)), CredentialProblem::NotForSigning);
    }
}

#[test]
fn a_wrong_password_or_a_missing_file_say_which_it_was() {
    let path = fixture("two-keys.p12");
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
    let later = Timestamp::now() + (24 * i64::from(SIMULATED_DAYS + 1)).hours();
    let voucher = read(INVOICE).unwrap().voucher;
    let refused = sign_voucher(&voucher, &an_issuer(), &simulated(), later);
    assert_eq!(problem(refused), CredentialProblem::OutOfDate);
    assert_eq!(problem(simulated().for_documents(later)), CredentialProblem::OutOfDate);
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
fn a_number_of_the_authoritys_own_is_never_an_identification() {
    let entity = "CN=Entity,O=Certification  Entity,C=EC";
    let person = "CN=ANA PEREZ,2.5.4.5=1000000001,O=CERTIFICATION ENTITY,C=EC";
    let told = |held: &Signer| -> Vec<(IdentificationKind, String)> {
        held.identifications.iter().map(|held| (held.kind, held.number.clone())).collect()
    };
    let bare = signer(&certified(entity, person, &[]));
    assert_eq!((told(&bare), bare.organization), (vec![], None));
    assert_eq!(bare.subject_serial.as_deref(), Some("1000000001"));

    let fields = [(RUC_FIELD, OTHER_RUC), (CEDULA_FIELD, " 0000000001")];
    let held = signer(&certified(entity, person, &fields));
    let card = (IdentificationKind::IdentityCard, "0000000001".to_owned());
    let tax = (IdentificationKind::TaxNumber, OTHER_RUC.to_owned());
    assert_eq!((told(&held), held.name.as_str()), (vec![card.clone(), tax], "ANA PEREZ"));
    assert_eq!(held.subject_serial.as_deref(), Some("1000000001"));

    let standard = "CN=ANA,2.5.4.5=IDCEC-0000000001,2.5.4.97=VATES-B12345678,O=ACME,C=EC";
    let held = signer(&certified(entity, standard, &[(CEDULA_FIELD, "0000000001")]));
    let company = (IdentificationKind::VatNumber, "B12345678".to_owned());
    assert_eq!((told(&held), held.subject_serial), (vec![card.clone(), company], None));
    assert_eq!(held.organization.as_deref(), Some("ACME"));

    let repeated = "CN=ANA,2.5.4.5=0000000001";
    let held = signer(&certified(entity, repeated, &[(CEDULA_FIELD, "0000000001")]));
    assert_eq!((told(&held), held.subject_serial), (vec![card], None));
    let own = signer(&certified("CN=ANA,O=ACME", "CN=ANA,O=ACME", &[]));
    assert_eq!(own.organization.as_deref(), Some("ACME"));
}

#[test]
fn a_signature_of_another_ruc_signs_nothing_and_one_naming_none_is_left_to_the_sri() {
    let issuer = an_issuer();
    let voucher = read(INVOICE).unwrap().voucher;
    let others = naming("CN=Otra", Some(OTHER_RUC));
    let refused = sign_voucher(&voucher, &issuer, &others, Timestamp::now());
    assert_eq!(problem(refused), CredentialProblem::NotTheIssuers);
    issued_to(&naming("CN=Propia", Some(&issuer.ruc)), &issuer.ruc).unwrap();
    issued_to(&simulated(), &issuer.ruc).unwrap();
}
