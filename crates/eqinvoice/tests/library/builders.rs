use std::path::PathBuf;

use eqinvoice::{
    AnyVoucher, Buyer, BuyerKind, Credential, Decimal, Environment, Establishment, GuideItem,
    Issued, Issuer, Line, Modified, Numbered, Payment, PaymentForm, Recipient, Reference,
    RemissionGuide, RetentionTax, SIMULATED_SUBJECT, SimulatedSri, Sri, SupportDocument, Taxpayer,
    Voucher, VoucherKind, Withholding, access_key, price_line, read, sign_voucher,
    simulated_credential, tax_on, withhold,
};
use jiff::Timestamp;
use jiff::civil::{Date, date};
use roxmltree::Node;
use rust_decimal::dec;

pub const RUC: &str = "1790011223001";
pub const ISSUED_ON: Date = date(2026, 10, 27);
pub const CASH: PaymentForm = PaymentForm::WithoutFinancialSystem;
pub const TRANSFER: PaymentForm = PaymentForm::WithFinancialSystem;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

pub fn an_issuer() -> Issuer {
    Issuer {
        legal_name: "ACME COMERCIAL S.A.S.".into(),
        ruc: RUC.into(),
        head_office_address: "AV. UNIVERSITARIA 10-20, LOJA".into(),
        keeps_accounts: true,
        trade_name: Some("Acme Shop".into()),
        special_taxpayer: None,
        withholding_agent: None,
        rimpe: false,
        system_provider_ruc: Some(RUC.into()),
        popular_business: false,
    }
}

pub fn a_taxpayer() -> Taxpayer {
    let office = |number: &str, address: &str, head_office| Establishment {
        number: number.into(),
        address: address.into(),
        trade_name: None,
        head_office,
        open: head_office,
    };
    Taxpayer {
        ruc: RUC.into(),
        legal_name: "ACME COMERCIAL S.A.S.".into(),
        active: true,
        regime: "GENERAL".into(),
        keeps_accounts: true,
        withholding_agent: false,
        special_taxpayer: false,
        activity: "VENTA AL POR MAYOR DE COMPUTADORAS".into(),
        establishments: vec![
            office("001", "LOJA / LOJA / SUCRE / AV. UNIVERSITARIA 10-20", true),
            office("002", "LOJA / LOJA / EL VALLE / AV. SALVADOR BUSTAMANTE", false),
        ],
        category: String::new(),
    }
}

pub fn a_line() -> Line {
    Line {
        code: "SKU-1".into(),
        description: "Cafe molido (500 g)".into(),
        quantity: dec!(2),
        unit_price: dec!(4.347826),
        discount: dec!(0),
        subtotal: dec!(8.70),
        vat: dec!(1.30),
        rate_code: "4".into(),
        rate_percentage: dec!(15.00),
    }
}

fn an_untaxed_line() -> Line {
    Line {
        code: "SKU-2".into(),
        description: "Arroz (1 kg)".into(),
        quantity: dec!(3),
        unit_price: dec!(1.100000),
        discount: dec!(0),
        subtotal: dec!(3.30),
        vat: dec!(0),
        rate_code: "0".into(),
        rate_percentage: dec!(0.00),
    }
}

/// A line of one unit, priced as the SRI rounds.
pub fn priced(code: &str, description: &str, price: Decimal, rate_code: &str) -> Line {
    price_line(code, description, dec!(1), price, rate_code, dec!(0)).unwrap()
}

pub fn a_buyer(kind: BuyerKind, identification: &str, name: &str, email: &str) -> Buyer {
    Buyer {
        kind,
        identification: Some(identification.into()),
        name: Some(name.into()),
        email: Some(email.into()),
        address: None,
    }
}

pub fn a_key(kind: VoucherKind, sequential: u64) -> String {
    access_key(ISSUED_ON, kind, RUC, Environment::Test, "001", "001", sequential).unwrap()
}

fn numbered(kind: VoucherKind) -> Numbered {
    Numbered {
        kind,
        environment: Environment::Test,
        access_key: a_key(kind, 7),
        establishment: "001".into(),
        point: "001".into(),
        sequential: 7,
        establishment_address: "AV. UNIVERSITARIA 10-20, LOJA".into(),
        issued_on: ISSUED_ON,
    }
}

pub fn paid(form: PaymentForm, amount: Decimal) -> Payment {
    Payment { form, amount }
}

fn modified(reason: &str) -> Option<Modified> {
    Some(Modified {
        number: "001-001-000000003".into(),
        issued_on: date(2026, 10, 20),
        reason: reason.into(),
    })
}

/// An invoice, a note or a settlement.
pub fn a_priced(kind: VoucherKind) -> Voucher {
    let invoice = Voucher {
        numbered: numbered(kind),
        buyer: a_buyer(BuyerKind::Cedula, "1104680135", "Ana Perez & Hijos", "ana@example.com"),
        lines: vec![a_line(), an_untaxed_line()],
        payments: vec![paid(CASH, dec!(10.00)), paid(TRANSFER, dec!(3.30))],
        modified: None,
        extra: vec![],
    };
    match kind {
        VoucherKind::CreditNote => {
            Voucher { modified: modified("Devolucion"), payments: vec![], ..invoice }
        }
        VoucherKind::DebitNote => Voucher {
            modified: modified(""),
            lines: vec![
                priced("", "Intereses por mora", dec!(10.00), "4"),
                priced("", "Gastos de cobranza", dec!(3.30), "0"),
            ],
            payments: vec![paid(TRANSFER, dec!(14.80))],
            ..invoice
        },
        VoucherKind::PurchaseSettlement => Voucher {
            buyer: Buyer {
                address: Some("BARRIO SAN ISIDRO, LOJA".into()),
                ..a_buyer(BuyerKind::Cedula, "1104680135", "Ana Perez", "ana@example.com")
            },
            ..invoice
        },
        _ => invoice,
    }
}

pub fn an_invoice() -> Voucher {
    a_priced(VoucherKind::Invoice)
}

fn an_item(description: &str, quantity: Decimal, code: &str) -> GuideItem {
    GuideItem {
        description: description.into(),
        quantity,
        code: Some(code.into()),
        extra_code: None,
        details: vec![],
    }
}

pub fn a_guide() -> RemissionGuide {
    RemissionGuide {
        numbered: numbered(VoucherKind::RemissionGuide),
        carrier: a_buyer(
            BuyerKind::Ruc,
            "1790011224001",
            "TRANSPORTES DEL SUR S.A.",
            "flota@example.com",
        ),
        plate: "LBA-1234".into(),
        departure: "AV. UNIVERSITARIA 10-20, LOJA".into(),
        starts_on: ISSUED_ON,
        ends_on: date(2026, 10, 28),
        recipients: vec![Recipient {
            identification: "1104680135".into(),
            name: "Ana Perez & Hijos".into(),
            address: "CALLE SUCRE 5-12, ZAMORA".into(),
            reason: "Venta".into(),
            items: vec![
                GuideItem {
                    details: vec![("Lote".into(), "A-12".into())],
                    ..an_item("Cafe molido (500 g)", dec!(2), "SKU-1")
                },
                an_item("Arroz (1 kg)", dec!(3), "SKU-2"),
            ],
            route: Some("Loja - Zamora".into()),
            destination: None,
            customs_document: None,
            supporting: Some(Reference {
                document_code: "01".into(),
                number: "001-001-000000007".into(),
                issued_on: ISSUED_ON,
                authorization: Some(a_key(VoucherKind::Invoice, 7)),
            }),
        }],
        extra: vec![],
    }
}

pub fn a_withholding() -> Withholding {
    let retentions = vec![
        withhold(RetentionTax::Income, "303", dec!(100), Some(dec!(10))).unwrap(),
        withhold(RetentionTax::Vat, "1", dec!(15), None).unwrap(),
    ];
    Withholding {
        numbered: numbered(VoucherKind::Withholding),
        subject: a_buyer(
            BuyerKind::Ruc,
            "1790011224001",
            "PROVEEDORA DEL SUR S.A.",
            "pagos@example.com",
        ),
        fiscal_period: date(2026, 10, 1),
        documents: vec![SupportDocument {
            support_code: "01".into(),
            document: Reference {
                document_code: "01".into(),
                number: "002-001-000000045".into(),
                issued_on: date(2026, 10, 25),
                authorization: Some(a_key(VoucherKind::Invoice, 7)),
            },
            taxes: vec![tax_on(dec!(100), "4").unwrap()],
            retentions,
            payments: vec![paid(TRANSFER, dec!(115.00))],
            registered_on: Some(ISSUED_ON),
            abroad: None,
        }],
        related_party: false,
        subject_type: None,
        extra: vec![],
    }
}

pub fn a_voucher(kind: VoucherKind) -> AnyVoucher {
    match kind {
        VoucherKind::RemissionGuide => a_guide().into(),
        VoucherKind::Withholding => a_withholding().into(),
        _ => a_priced(kind).into(),
    }
}

pub fn a_credential() -> Credential {
    simulated_credential(SIMULATED_SUBJECT).unwrap()
}

pub fn signed_by(voucher: &AnyVoucher, issuer: &Issuer) -> Vec<u8> {
    sign_voucher(voucher, issuer, &a_credential(), Timestamp::now()).unwrap()
}

pub fn signed(voucher: impl Into<AnyVoucher>) -> Vec<u8> {
    signed_by(&voucher.into(), &an_issuer())
}

pub fn authorized_by(voucher: &AnyVoucher, issuer: &Issuer) -> Issued {
    let sri = SimulatedSri::default();
    assert!(sri.send(&signed_by(voucher, issuer)).unwrap().received);
    let answer = sri.authorize(&voucher.numbered().access_key).unwrap().unwrap();
    read(&answer.record).unwrap()
}

pub fn authorized(voucher: impl Into<AnyVoucher>) -> Issued {
    authorized_by(&voucher.into(), &an_issuer())
}

/// The first element of a path of tags below a node, such as infoFactura/pagos.
pub fn at<'a, 'd>(node: Node<'a, 'd>, path: &str) -> Option<Node<'a, 'd>> {
    path.split('/')
        .try_fold(node, |held, tag| held.children().find(|child| child.tag_name().name() == tag))
}

pub fn text_at<'a>(node: Node<'a, '_>, path: &str) -> Option<&'a str> {
    at(node, path).map(|held| held.text().unwrap_or_default())
}

pub fn all<'a, 'd>(node: Node<'a, 'd>, tag: &'a str) -> impl Iterator<Item = Node<'a, 'd>> {
    node.descendants().filter(move |held| held.tag_name().name() == tag)
}
