use std::fs;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;

use eqinvoice::ride::{Logo, NAME_GAP, NAME_SIZE};
use eqinvoice::{
    AnyVoucher, Authorization, Buyer, BuyerKind, Environment, Error, Establishment, GuideItem,
    Line, Message, Payment, PaymentForm, Reception, Recipient, Reference, RetentionTax,
    SIMULATED_SUBJECT, SimulatedRegistry, SimulatedSri, Sri, SupportDocument, Taxpayer, Voucher,
    VoucherKind, access_key, issue_date, price_line, sign_voucher, simulated_credential, tax_on,
    withhold,
};
use jiff::civil::Date;
use jiff::{Timestamp, ToSpan};
use rust_decimal::dec;
use serde_json::json;
use tempfile::TempDir;

use crate::book::{Book, Series};
use crate::desk::{Desk, IssuerOptions, Journey, MOST_RENUMBERINGS, Party};
use crate::errors::{Broken, Result};
use crate::model::{Extra, Filed, Previewed, Profile, Standing, StandingField, unnumbered};

const RUC: &str = "1790011223001";
const CLIENT: &str = "1790011224001";
const PERSON: &str = "1104680135";
const TRANSFER: PaymentForm = PaymentForm::WithFinancialSystem;
const INVOICE: VoucherKind = VoucherKind::Invoice;
const TEST: Environment = Environment::Test;
const SERIES: Series =
    Series { environment: TEST, kind: INVOICE, establishment: "001", point: "100" };
const BRAND: [&str; 3] = ["mark.svg", "name.svg", "PlusJakartaSans-ExtraBold.ttf"];

struct Unreachable;

impl Sri for Unreachable {
    fn send(&self, _: &[u8]) -> eqinvoice::Result<Reception> {
        Err(Error::SriUnavailable("no route".into()))
    }

    fn authorize(&self, _: &str) -> eqinvoice::Result<Option<Authorization>> {
        Err(Error::SriUnavailable("no route".into()))
    }
}

struct Returning;

fn returned() -> Message {
    Message {
        identifier: "35".into(),
        text: "ARCHIVO NO CUMPLE ESTRUCTURA XML".into(),
        detail: String::new(),
        kind: "ERROR".into(),
    }
}

impl Sri for Returning {
    fn send(&self, _: &[u8]) -> eqinvoice::Result<Reception> {
        Ok(Reception { received: false, messages: vec![returned()] })
    }

    fn authorize(&self, _: &str) -> eqinvoice::Result<Option<Authorization>> {
        Ok(None)
    }
}

struct Shared(Arc<dyn Sri + Send + Sync>);

impl Sri for Shared {
    fn send(&self, document: &[u8]) -> eqinvoice::Result<Reception> {
        self.0.send(document)
    }

    fn authorize(&self, access_key: &str) -> eqinvoice::Result<Option<Authorization>> {
        self.0.authorize(access_key)
    }
}

fn an_office(number: &str, trade_name: Option<&str>, head: bool, open: bool) -> Establishment {
    Establishment {
        number: number.into(),
        address: format!("LOJA / LOJA / SUCRE / OFICINA {number}"),
        trade_name: trade_name.map(Into::into),
        head_office: head,
        open,
    }
}

fn a_taxpayer(ruc: &str, legal_name: &str) -> Taxpayer {
    Taxpayer {
        ruc: ruc.into(),
        legal_name: legal_name.into(),
        active: true,
        regime: "GENERAL".into(),
        keeps_accounts: true,
        withholding_agent: false,
        special_taxpayer: false,
        activity: "VENTA AL POR MAYOR DE COMPUTADORAS".into(),
        establishments: vec![
            an_office("001", None, true, true),
            an_office("002", None, false, false),
        ],
        category: String::new(),
    }
}

fn an_issuer() -> Taxpayer {
    a_taxpayer(RUC, "ACME COMERCIAL S.A.S.")
}

fn a_desk_of(root: &Path, sri: Arc<dyn Sri + Send + Sync>, issuer: Taxpayer) -> Desk {
    let retired = Taxpayer { active: false, ..a_taxpayer("0990011223001", "OTRO S.A.") };
    Desk {
        book: Book::new(root),
        registry: Box::new(SimulatedRegistry::new([
            issuer,
            a_taxpayer(CLIENT, "CLIENTE S.A.S."),
            retired,
        ])),
        sri_for: Box::new(move |_| Box::new(Shared(sri.clone()))),
        signature: Box::new(|| simulated_credential(SIMULATED_SUBJECT)),
        clock: Box::new(Timestamp::now),
        wait: Box::new(|_| {}),
    }
}

/// A desk over that folder, with its issuer and a client in the book.
fn a_desk(root: &TempDir, sri: impl Sri + Send + Sync + 'static) -> Desk {
    a_desk_with(root, Arc::new(sri))
}

fn a_desk_with(root: &TempDir, sri: Arc<dyn Sri + Send + Sync>) -> Desk {
    let desk = a_desk_of(root.path(), sri, an_issuer());
    configured(&desk, Some("001"), IssuerOptions::default()).unwrap();
    let email = Some("pagos@cliente.ec".to_owned());
    desk.register_client(Party { identification: CLIENT.into(), email, ..Party::default() })
        .unwrap();
    desk
}

fn configured(desk: &Desk, office: Option<&str>, options: IssuerOptions) -> Result<Profile> {
    desk.configure(RUC, TEST, office, "100", options)
}

fn a_folder() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn service() -> Line {
    price_line("DEV", "Desarrollo de software", dec!(1), dec!(500), "4", dec!(0)).unwrap()
}

fn a_draft(desk: &Desk) -> String {
    desk.draft_invoice(CLIENT, vec![service()], TRANSFER, vec![]).unwrap().draft.identifier
}

fn an_invoice(desk: &Desk) -> Filed {
    desk.issue(&a_draft(desk)).unwrap()
}

fn priced(voucher: &AnyVoucher) -> &Voucher {
    voucher.priced().unwrap()
}

fn numbered(sequentials: RangeInclusive<u64>) -> Vec<String> {
    sequentials.map(|sequential| format!("001-100-{sequential:09}")).collect()
}

fn number(sequential: u64) -> String {
    numbered(sequential..=sequential).remove(0)
}

fn unavailable(broken: &Broken) -> bool {
    matches!(broken, Broken::Library(Error::SriUnavailable(_)))
}

fn today() -> Date {
    issue_date(Timestamp::now())
}

#[test]
fn the_issuer_is_configured_as_the_registry_holds_it() {
    let root = a_folder();
    let desk = a_desk_of(root.path(), Arc::new(SimulatedSri::default()), an_issuer());
    assert!(matches!(desk.profile(), Err(Broken::NotInBook(_))));
    let profile = configured(&desk, Some("001"), IssuerOptions::default()).unwrap();
    assert_eq!(profile.issuer.legal_name, "ACME COMERCIAL S.A.S.");
    assert!(profile.issuer.keeps_accounts);
    assert_eq!(profile.establishment_address, "LOJA / LOJA / SUCRE / OFICINA 001");
    assert_eq!(Book::new(root.path()).profile().unwrap(), profile);
}

#[test]
fn the_issuer_takes_the_trade_name_of_its_establishment_and_the_head_office_by_default() {
    let root = a_folder();
    let issuer = Taxpayer {
        establishments: vec![
            an_office("001", Some("ACME COMERCIAL S.A.S."), false, true),
            an_office("002", Some("ACME SHOP"), true, true),
        ],
        ..an_issuer()
    };
    let desk = a_desk_of(root.path(), Arc::new(Unreachable), issuer);
    let named = |office| configured(&desk, office, IssuerOptions::default()).unwrap();
    assert_eq!(named(Some("002")).issuer.trade_name.as_deref(), Some("ACME SHOP"));
    assert_eq!(named(Some("001")).issuer.trade_name, None);
    assert_eq!(named(None).establishment, "002");
    assert_eq!(named(Some("")).establishment, "002");
}

#[test]
fn an_agent_or_special_taxpayer_issues_with_its_numbers() {
    let root = a_folder();
    let issuer = Taxpayer { withholding_agent: true, special_taxpayer: true, ..an_issuer() };
    let desk = a_desk_of(root.path(), Arc::new(Unreachable), issuer);
    assert!(configured(&desk, None, IssuerOptions::default()).is_err());
    let options = IssuerOptions {
        withholding_agent: Some("1".into()),
        special_taxpayer: Some("5368".into()),
        system_provider_ruc: Some(RUC.into()),
    };
    let issuer = configured(&desk, None, options).unwrap().issuer;
    assert_eq!(issuer.withholding_agent.as_deref(), Some("1"));
    assert_eq!(issuer.special_taxpayer.as_deref(), Some("5368"));
    assert_eq!(issuer.system_provider_ruc.as_deref(), Some(RUC));
}

#[test]
fn an_unknown_ruc_an_inactive_one_or_a_closed_establishment_cannot_issue() {
    let root = a_folder();
    let desk = a_desk_of(root.path(), Arc::new(Unreachable), an_issuer());
    for (ruc, office) in
        [("1100000000001", "001"), ("0990011223001", "001"), (RUC, "002"), (RUC, "009")]
    {
        let refused = desk.configure(ruc, TEST, Some(office), "100", IssuerOptions::default());
        assert!(matches!(refused, Err(Broken::Refused(_))), "{ruc} {office}");
    }
    for point in ["", "1", "0001", "a01", "../../x", "١٠٠"] {
        let refused = desk.configure(RUC, TEST, None, point, IssuerOptions::default());
        assert!(matches!(refused, Err(Broken::Refused(_))), "{point}");
    }
    assert!(matches!(desk.profile(), Err(Broken::NotInBook(_))));
}

#[test]
fn a_ruc_client_is_named_by_the_registry_and_any_other_by_hand() {
    let root = a_folder();
    let desk = a_desk_of(root.path(), Arc::new(Unreachable), an_issuer());
    let party = |identification: &str, name: Option<&str>, foreign| Party {
        identification: identification.into(),
        name: name.map(Into::into),
        foreign,
        ..Party::default()
    };
    let kept = |party| desk.register_client(party).unwrap();
    assert_eq!(kept(party(CLIENT, Some("Otro"), false)).name.as_deref(), Some("CLIENTE S.A.S."));
    let nameless = desk.register_client(party(PERSON, None, false));
    assert!(matches!(nameless, Err(Broken::Refused(_))));
    assert_eq!(kept(party(PERSON, Some("Ana Perez"), false)).kind, BuyerKind::Cedula);
    assert_eq!(kept(party("AB123", Some("Ana Perez"), false)).kind, BuyerKind::Passport);
    assert_eq!(kept(party("EXT-1", Some("Foreign Inc."), true)).kind, BuyerKind::Foreign);
    let held = |clients: Vec<Buyer>| -> Vec<_> {
        clients.into_iter().filter_map(|client| client.identification).collect()
    };
    assert_eq!(held(desk.clients().unwrap()), [PERSON, CLIENT, "AB123", "EXT-1"]);
    assert_eq!(held(desk.forget_client("EXT-1").unwrap()), [PERSON, CLIENT, "AB123"]);
    assert!(matches!(desk.forget_client("EXT-1"), Err(Broken::NotInBook(_))));
}

#[test]
fn no_name_reaches_out_of_the_book() {
    let root = a_folder();
    let desk = a_desk(&root, Unreachable);
    fs::write(root.path().join("outside.json"), "{}").unwrap();
    for name in ["../outside", "..", ".", "", ".. ", "/etc/passwd", "a\\b", "C:outside", "a\0b"] {
        assert!(matches!(desk.book.client(name), Err(Broken::NotInBook(_))), "{name}");
        assert!(matches!(desk.forget_client(name), Err(Broken::NotInBook(_))), "{name}");
        assert!(matches!(desk.discard(name), Err(Broken::NotInBook(_))), "{name}");
        assert!(matches!(desk.check(name, INVOICE), Err(Broken::NotInBook(_))), "{name}");
    }
    assert!(root.path().join("outside.json").is_file());
}

#[test]
fn a_draft_comes_with_the_voucher_it_would_be_and_a_printed_preview() {
    let root = a_folder();
    let desk = a_desk(&root, Unreachable);
    let previewed = desk.draft_invoice(CLIENT, vec![service()], TRANSFER, vec![]).unwrap();
    let voucher = priced(&previewed.voucher);
    assert_eq!((voucher.numbered.number(), voucher.total()), (number(1), dec!(575)));
    assert_eq!(voucher.payments, [Payment { form: TRANSFER, amount: dec!(575) }]);
    assert_eq!(voucher.buyer.email.as_deref(), Some("pagos@cliente.ec"));
    assert!(fs::read(&previewed.preview).unwrap().starts_with(b"%PDF"));
    let [waiting] = &desk.drafts().unwrap()[..] else { panic!("one draft") };
    assert_eq!(waiting.draft, previewed.draft);
    assert!(desk.discard(&previewed.draft.identifier).unwrap().is_empty());
    assert!(!previewed.preview.exists());
}

#[test]
fn a_draft_needs_a_line_and_a_client_in_the_book() {
    let root = a_folder();
    let desk = a_desk(&root, Unreachable);
    let empty = desk.draft_invoice(CLIENT, vec![], TRANSFER, vec![]);
    assert!(matches!(empty, Err(Broken::Refused(_))));
    let nobody = desk.draft_invoice("0999999999", vec![service()], TRANSFER, vec![]);
    assert!(matches!(nobody, Err(Broken::NotInBook(_))));
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.into(), value.into())
}

fn standing(name: &str, value: &str, kinds: &[VoucherKind]) -> StandingField {
    StandingField { name: name.into(), value: value.into(), kinds: kinds.to_vec() }
}

fn billed(desk: &Desk, extra: Extra) -> Result<Previewed> {
    desk.draft_invoice(CLIENT, vec![service()], TRANSFER, extra)
}

#[test]
fn a_voucher_carries_its_own_fields_as_they_were_approved() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let asked =
        vec![pair(" Orden de compra ", "\nOC\n 12 "), pair("Obs", "uno"), pair("Obs", "dos")];
    let drafted = billed(&desk, asked).unwrap();
    let fields = [pair("Orden de compra", "OC 12"), pair("Obs", "uno"), pair("Obs", "dos")];
    assert_eq!(drafted.voucher.extra(), fields);
    desk.keep_extra_field(standing("Teléfono", "0999999999", &[])).unwrap();
    let filed = desk.issue(&drafted.draft.identifier).unwrap();
    assert_eq!((filed.standing, filed.voucher.extra()), (Standing::Authorized, &fields[..]));
}

#[test]
fn the_books_fields_go_on_new_drafts_of_their_kinds_unless_one_of_the_voucher_replaces_them() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    assert!(desk.extra_fields().unwrap().is_empty());
    let sold = an_invoice(&desk).voucher.number();
    let charges = [INVOICE, VoucherKind::DebitNote];
    desk.keep_extra_field(standing("Teléfono", "0999999999", &[])).unwrap();
    let kept = desk.keep_extra_field(standing("Cuenta", "Banco 1", &charges)).unwrap();
    assert_eq!(kept[0].kinds, VoucherKind::ALL);
    assert_eq!(kept[1], standing("Cuenta", "Banco 1", &charges));
    let (phone, bank) = (pair("Teléfono", "0999999999"), pair("Cuenta", "Banco 1"));

    let invoice = billed(&desk, vec![pair("Orden", "OC-12")]).unwrap().voucher;
    assert_eq!(invoice.extra(), [pair("Orden", "OC-12"), phone.clone(), bank.clone()]);
    let other = billed(&desk, vec![pair("CUENTA", "Banco 2")]).unwrap().voucher;
    assert_eq!(other.extra(), [pair("CUENTA", "Banco 2"), phone.clone()]);
    let note = desk.draft_credit_note(&sold, "Devolucion", vec![], vec![]).unwrap().voucher;
    assert_eq!(note.extra(), std::slice::from_ref(&phone));

    let changed = desk.keep_extra_field(standing("teléfono", "0888888888", &[INVOICE])).unwrap();
    assert_eq!((changed.len(), changed[0].value.as_str()), (2, "0888888888"));
    let left = desk.forget_extra_field("TELÉFONO").unwrap();
    assert_eq!(left, [standing("Cuenta", "Banco 1", &charges)]);
    assert!(matches!(desk.forget_extra_field("Teléfono"), Err(Broken::NotInBook(_))));
    assert_eq!(billed(&desk, vec![]).unwrap().voucher.extra(), [bank]);
    assert_eq!(desk.drafts().unwrap()[0].voucher.extra()[1], phone);
}

#[test]
fn a_field_the_voucher_already_gives_or_the_sri_would_not_take_is_refused() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let long = "x".repeat(301);
    for (name, value) in
        [("Email", "a@b.ec"), (" ruc proveedor", RUC), ("Obs", "  "), ("", "x"), ("Obs", &long)]
    {
        assert!(billed(&desk, vec![pair(name, value)]).is_err(), "{name}");
        assert!(desk.keep_extra_field(standing(name, value, &[])).is_err(), "{name}");
    }
    assert!(desk.extra_fields().unwrap().is_empty() && desk.drafts().unwrap().is_empty());
    let fields = |count| (0..count).map(|at| pair(&format!("Campo {at}"), "valor")).collect();
    assert!(billed(&desk, fields(14)).is_ok());
    let refused = billed(&desk, fields(15)).unwrap_err().to_string();
    assert!(refused.contains("16 extra fields"), "{refused}");
}

#[test]
fn issuing_numbers_signs_and_files_each_voucher_once_authorized() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let filed = [an_invoice(&desk), an_invoice(&desk)];
    assert!(filed.iter().all(|filed| filed.standing == Standing::Authorized));
    assert_eq!(filed.each_ref().map(|filed| filed.voucher.number()), [number(1), number(2)]);
    let printed = filed[0].printed.as_ref().unwrap();
    assert!(fs::read(printed).unwrap().starts_with(b"%PDF"));
    assert!(desk.drafts().unwrap().is_empty());
    assert_eq!(desk.vouchers().unwrap(), filed);
}

#[test]
fn a_voucher_the_sri_returns_is_filed_as_refused_with_its_reasons() {
    let root = a_folder();
    let desk = a_desk(&root, Returning);
    let filed = an_invoice(&desk);
    assert_eq!((filed.standing, &filed.messages[..]), (Standing::Refused, &[returned()][..]));
    assert_eq!(desk.check(&filed.voucher.number(), INVOICE).unwrap(), filed);
    let note = desk.draft_credit_note(&filed.voucher.number(), "Devolucion", vec![], vec![]);
    assert!(matches!(note, Err(Broken::Refused(_))));
}

#[test]
fn an_unreachable_sri_leaves_the_voucher_pending_until_it_is_checked() {
    let root = a_folder();
    let desk = a_desk(&root, Unreachable);
    let broken = desk.issue(&a_draft(&desk)).unwrap_err();
    assert!(unavailable(&broken));
    assert!(broken.to_string().starts_with("001-100-000000001 is filed as pending"), "{broken}");
    assert_eq!(desk.vouchers().unwrap()[0].standing, Standing::Pending);
    assert!(desk.drafts().unwrap().is_empty());
    let checked = a_desk(&root, SimulatedSri::default()).check(&number(1), INVOICE).unwrap();
    assert!(checked.standing == Standing::Authorized && checked.printed.is_some());
}

#[test]
fn a_signature_that_cannot_sign_gives_its_number_back() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let draft = a_draft(&desk);
    let late = Desk {
        clock: Box::new(|| Timestamp::now() + (24 * 365 * 20).hours()),
        ..a_desk(&root, SimulatedSri::default())
    };
    let refused = late.issue(&draft);
    assert!(matches!(refused, Err(Broken::Library(Error::CredentialRefused { .. }))));
    assert_eq!(desk.issue(&draft).unwrap().voucher.number(), number(1));
}

#[test]
fn a_credit_note_offsets_an_authorized_invoice_and_never_exceeds_it() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let sold = an_invoice(&desk).voucher;
    let whole = desk.draft_credit_note(&sold.number(), "Devolucion", vec![], vec![]).unwrap();
    let note = priced(&whole.voucher);
    assert!(note.numbered.kind == VoucherKind::CreditNote && note.payments.is_empty());
    assert_eq!(note.modified.as_ref().unwrap().number, sold.number());
    assert_eq!(note.total(), priced(&sold).total());
    let more = Line { subtotal: dec!(600), ..service() };
    let refused = desk.draft_credit_note(&sold.number(), "Devolucion", vec![more], vec![]);
    assert!(matches!(refused, Err(Broken::Refused(_))));
    let issued = desk.issue(&whole.draft.identifier).unwrap();
    assert_eq!((issued.standing, issued.voucher.number()), (Standing::Authorized, number(1)));
    assert_eq!(desk.check(&number(1), VoucherKind::CreditNote).unwrap(), issued);
    let unknown = desk.draft_credit_note(&number(9), "Devolucion", vec![], vec![]);
    assert!(matches!(unknown, Err(Broken::NotInBook(_))));
}

#[test]
fn the_sales_add_up_what_the_sri_authorized_and_list_what_awaits_it() {
    let root = a_folder();
    let sri: Arc<dyn Sri + Send + Sync> = Arc::new(SimulatedSri::default());
    let desk = a_desk_with(&root, sri);
    let sold = an_invoice(&desk).voucher.number();
    let issued = |previewed: crate::model::Previewed| desk.issue(&previewed.draft.identifier);
    issued(desk.draft_credit_note(&sold, "Devolucion", vec![], vec![]).unwrap()).unwrap();
    an_invoice(&desk);
    let interest = price_line("", "Intereses", dec!(1), dec!(20), "4", dec!(0)).unwrap();
    issued(desk.draft_debit_note(&sold, vec![interest], TRANSFER, vec![]).unwrap()).unwrap();
    let lost = a_desk(&root, Unreachable);
    assert!(lost.issue(&a_draft(&lost)).is_err());
    let report = desk.sales(today(), today()).unwrap();
    let sales = &report.sales;
    assert_eq!((sales.invoices, sales.credit_notes, sales.debit_notes), (2, 1, 1));
    let [taxed] = &sales.rates[..] else { panic!("one rate") };
    assert_eq!((taxed.gross, taxed.net, taxed.vat), (dec!(1020), dec!(520), dec!(78)));
    let [pending] = &report.pending[..] else { panic!("one pending") };
    assert_eq!((pending.kind, &pending.number), (INVOICE, &number(3)));
}

#[test]
fn a_purchase_settlement_pays_a_supplier_without_ruc() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let address = Some("BARRIO SAN ISIDRO, LOJA".to_owned());
    let party = Party {
        identification: PERSON.into(),
        name: Some("Ana Perez".into()),
        address: address.clone(),
        ..Party::default()
    };
    desk.register_client(party).unwrap();
    let draft =
        desk.draft_purchase_settlement(PERSON, vec![service()], TRANSFER, vec![]).unwrap().draft;
    let filed = desk.issue(&draft.identifier).unwrap();
    assert_eq!(filed.standing, Standing::Authorized);
    assert_eq!(filed.voucher.party().address, address);
    assert!(desk.sales(today(), today()).unwrap().sales.rates.is_empty());
}

#[test]
fn a_remission_guide_carries_what_an_invoice_sold() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let sold = an_invoice(&desk).voucher;
    let recipient = Recipient {
        identification: CLIENT.into(),
        name: "CLIENTE S.A.S.".into(),
        address: "AV. AMAZONAS N10-20, QUITO".into(),
        reason: "Venta".into(),
        items: vec![GuideItem {
            description: "Servidor".into(),
            quantity: dec!(1),
            code: Some("SRV-1".into()),
            extra_code: None,
            details: vec![],
        }],
        route: None,
        destination: None,
        customs_document: None,
        supporting: Some(desk.reference(&sold.number()).unwrap()),
    };
    let journey = |ends_on| Journey {
        carrier: CLIENT.into(),
        plate: "LBA-1234".into(),
        departure: "LOJA".into(),
        starts_on: today(),
        ends_on,
    };
    let backwards = desk.draft_remission_guide(
        journey(today().yesterday().unwrap()),
        vec![recipient.clone()],
        vec![],
    );
    assert!(matches!(backwards, Err(Broken::Refused(_))));
    let empty = Recipient { items: vec![], ..recipient.clone() };
    assert!(desk.draft_remission_guide(journey(today()), vec![empty], vec![]).is_err());
    let draft =
        desk.draft_remission_guide(journey(today()), vec![recipient], vec![]).unwrap().draft;
    let filed = desk.issue(&draft.identifier).unwrap();
    assert_eq!(filed.standing, Standing::Authorized);
    let AnyVoucher::RemissionGuide(guide) = &filed.voucher else { panic!("a guide") };
    let supporting = guide.recipients[0].supporting.as_ref().unwrap();
    assert_eq!(supporting.authorization.as_ref(), Some(&sold.numbered().access_key));
}

#[test]
fn a_withholding_keeps_what_was_withheld_from_a_purchase() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let income = withhold(RetentionTax::Income, "303", dec!(100), Some(dec!(10))).unwrap();
    let purchase = SupportDocument {
        support_code: "01".into(),
        document: Reference {
            document_code: "01".into(),
            number: "002-001-000000045".into(),
            issued_on: today(),
            authorization: None,
        },
        taxes: vec![tax_on(dec!(100), "4").unwrap()],
        retentions: vec![income],
        payments: vec![Payment { form: TRANSFER, amount: dec!(115) }],
        registered_on: None,
        abroad: None,
    };
    let draft = |documents| desk.draft_withholding(CLIENT, today(), documents, false, None, vec![]);
    let nothing = SupportDocument { retentions: vec![], ..purchase.clone() };
    assert!(matches!(draft(vec![nothing]), Err(Broken::Refused(_))));
    let filed = desk.issue(&draft(vec![purchase]).unwrap().draft.identifier).unwrap();
    assert_eq!(filed.standing, Standing::Authorized);
    let AnyVoucher::Withholding(held) = &filed.voucher else { panic!("a withholding") };
    assert_eq!((held.withheld(), held.fiscal_period.day()), (dec!(10), 1));
}

#[test]
fn a_draft_kept_by_version_1_1_still_issues() {
    let root = a_folder();
    let desk = a_desk(&root, SimulatedSri::default());
    let kept = json!({
        "identifier": "0a1b2c3d",
        "kind": "invoice",
        "buyer": {"kind": "ruc", "identification": CLIENT, "name": "CLIENTE S.A.S."},
        "lines": [service()],
        "payment_form": "20",
        "modified": null,
        "created_at": "2026-11-08T10:00:00.123456-05:00",
    });
    fs::create_dir_all(root.path().join("drafts")).unwrap();
    fs::write(root.path().join("drafts/0a1b2c3d.json"), kept.to_string()).unwrap();
    let filed = desk.issue("0a1b2c3d").unwrap();
    assert_eq!(filed.standing, Standing::Authorized);
    let paid = [Payment { form: TRANSFER, amount: dec!(575) }];
    assert_eq!(priced(&filed.voucher).payments, paid);
}

/// An SRI that already holds those numbers, sent by another system under its own keys.
fn an_sri_holding(sequentials: RangeInclusive<u64>) -> Arc<SimulatedSri> {
    let sri = SimulatedSri::default();
    let issuer = an_issuer().issuer(Default::default()).unwrap();
    let credential = simulated_credential(SIMULATED_SUBJECT).unwrap();
    for sequential in sequentials {
        let mut held = unnumbered(INVOICE, today());
        held.sequential = sequential;
        held.establishment = "001".into();
        held.point = "100".into();
        held.establishment_address = "LOJA".into();
        held.access_key =
            access_key(held.issued_on, INVOICE, RUC, TEST, "001", "100", sequential).unwrap();
        let voucher = Voucher {
            numbered: held,
            buyer: Buyer::final_consumer(),
            lines: vec![service()],
            payments: vec![Payment { form: TRANSFER, amount: dec!(575) }],
            modified: None,
            extra: vec![],
        };
        let now = Timestamp::now();
        let document = sign_voucher(&voucher.into(), &issuer, &credential, now).unwrap();
        assert!(sri.send(&document).unwrap().received);
    }
    Arc::new(sri)
}

#[test]
fn a_number_another_system_took_moves_the_voucher_to_the_next_free_one() {
    let root = a_folder();
    let desk = a_desk_with(&root, an_sri_holding(1..=1));
    let filed = an_invoice(&desk);
    assert_eq!((filed.standing, filed.voucher.number()), (Standing::Authorized, number(2)));
    assert_eq!(filed.replaced, numbered(1..=1));
    assert_eq!(
        filed.renumbered.as_deref(),
        Some(
            "The number changed to 001-100-000000002: the SRI already had 001-100-000000001 \
             registered under another access key"
        )
    );
    let folder = root.path().join("vouchers/test/invoice").join(number(1));
    let taken: Vec<Message> =
        serde_json::from_slice(&fs::read(folder.join("taken.json")).unwrap()).unwrap();
    assert_eq!(taken[0].identifier, "45");
    let gone = desk.check(&number(1), INVOICE).unwrap_err();
    assert!(gone.to_string().contains("under another access key"), "{gone}");
    assert_eq!(desk.vouchers().unwrap(), [filed]);
    assert!(desk.drafts().unwrap().is_empty());
    let after = an_invoice(&desk);
    assert_eq!((after.voucher.number(), after.renumbered), (number(3), None));
}

#[test]
fn several_numbers_taken_in_a_row_are_all_passed_over() {
    let root = a_folder();
    let sri = an_sri_holding(1..=3);
    let filed = an_invoice(&a_desk_with(&root, sri.clone()));
    assert_eq!((filed.standing, filed.voucher.number()), (Standing::Authorized, number(4)));
    assert_eq!(filed.replaced, numbered(1..=3));
    assert!(sri.authorize(&filed.voucher.numbered().access_key).unwrap().is_some());
}

#[test]
fn past_the_most_renumberings_nothing_goes_out_and_the_draft_stays() {
    let root = a_folder();
    let last = MOST_RENUMBERINGS as u64 + 1;
    let desk = a_desk_with(&root, an_sri_holding(1..=last));
    let draft = a_draft(&desk);
    let taken = desk.issue(&draft).unwrap_err();
    assert!(matches!(taken, Broken::NumbersTaken(_)));
    let said = taken.to_string();
    assert!(said.contains(&format!("{} to {}", number(1), number(last))), "{said}");
    assert!(said.contains(&format!("the draft {draft} is kept")), "{said}");
    assert!(desk.vouchers().unwrap().is_empty());
    assert_eq!(desk.drafts().unwrap()[0].draft.identifier, draft);
    let filed = desk.issue(&draft).unwrap();
    assert_eq!(filed.voucher.number(), number(last + 1));
}

#[test]
fn a_pending_voucher_whose_number_was_taken_is_renumbered_when_checked() {
    let root = a_folder();
    let lost = a_desk(&root, Unreachable);
    assert!(lost.issue(&a_draft(&lost)).is_err());
    let desk = a_desk_with(&root, an_sri_holding(1..=1));
    let checked = desk.check(&number(1), INVOICE).unwrap();
    assert_eq!((checked.standing, checked.voucher.number()), (Standing::Authorized, number(2)));
    assert_eq!(checked.replaced, numbered(1..=1));
}

#[test]
fn a_pending_voucher_out_of_numbers_goes_back_to_the_drafts() {
    let root = a_folder();
    let lost = a_desk(&root, Unreachable);
    assert!(lost.issue(&a_draft(&lost)).is_err());
    let desk = a_desk_with(&root, an_sri_holding(1..=MOST_RENUMBERINGS as u64 + 1));
    desk.keep_extra_field(standing("Teléfono", "0999999999", &[])).unwrap();
    let taken = desk.check(&number(1), INVOICE).unwrap_err();
    assert!(taken.to_string().contains("is kept to issue later"), "{taken}");
    let [kept] = &desk.drafts().unwrap()[..] else { panic!("one draft") };
    assert_eq!(priced(&kept.draft.voucher).lines, [service()]);
    assert!(kept.draft.voucher.extra().is_empty());
    assert!(desk.vouchers().unwrap().is_empty());
}

#[test]
fn each_kind_point_and_environment_numbers_its_own_series() {
    let root = a_folder();
    let book = Book::new(root.path());
    let others = [
        Series { kind: VoucherKind::CreditNote, ..SERIES },
        Series { point: "101", ..SERIES },
        Series { environment: Environment::Production, ..SERIES },
    ];
    assert_eq!([book.reserve(SERIES).unwrap(), book.reserve(SERIES).unwrap()], [1, 2]);
    for other in others {
        assert_eq!(book.reserve(other).unwrap(), 1, "{other:?}");
    }
}

#[test]
fn numbers_reserved_at_once_never_repeat() {
    let root = a_folder();
    let book = Book::new(root.path());
    let mut taken: Vec<u64> = std::thread::scope(|scope| {
        let held: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| [(); 5].map(|()| book.reserve(SERIES).unwrap())))
            .collect();
        held.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    taken.sort_unstable();
    assert_eq!(taken, (1..=40).collect::<Vec<_>>());
}

#[test]
fn the_brand_folder_gives_the_logo_and_can_size_its_name() {
    let root = a_folder();
    let book = Book::new(root.path());
    let brand = root.path().join("brand");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eqinvoice/tests/fixtures");
    assert_eq!(book.logo().unwrap(), None);
    fs::create_dir(&brand).unwrap();
    fs::copy(fixtures.join("mark.svg"), brand.join("logo.png")).unwrap();
    assert!(matches!(book.logo().unwrap(), Some(Logo::Image(_))));
    for name in BRAND {
        fs::copy(fixtures.join(name), brand.join(name)).unwrap();
    }
    let sized = || match book.logo().unwrap() {
        Some(Logo::Mark(mark)) => (mark.name_size, mark.gap),
        other => panic!("{other:?}"),
    };
    assert_eq!(sized(), (NAME_SIZE, NAME_GAP));
    fs::write(brand.join("lockup.json"), r#"{"name_size": 0.76}"#).unwrap();
    assert_eq!(sized(), (0.76, NAME_GAP));
}
