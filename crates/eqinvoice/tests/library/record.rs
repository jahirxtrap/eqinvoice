use std::fs;

use eqinvoice::{
    AnyVoucher, Error, Issuer, Reference, RetentionTax, VoucherKind, Withholding, read,
    read_voucher,
};
use jiff::civil::date;
use rust_decimal::dec;

use crate::builders::{
    CASH, RUC, TRANSFER, a_priced, a_voucher, an_invoice, an_issuer, authorized, authorized_by,
    fixture, paid, signed,
};

fn elsewhere(name: &str) -> String {
    fs::read_to_string(fixture("bryancalisto").join(name)).unwrap()
}

#[test]
fn every_kind_reads_back_as_the_voucher_it_was_built_from() {
    for kind in VoucherKind::ALL {
        let voucher = a_voucher(*kind);
        assert_eq!(read_voucher(&signed(voucher.clone())).unwrap(), voucher, "{kind}");
        assert_eq!(authorized(voucher.clone()).voucher, voucher, "{kind}");
    }
}

#[test]
fn every_kind_reads_from_the_records_kept() {
    for kind in VoucherKind::ALL {
        let kept = |name: &str| fs::read_to_string(fixture("documents").join(name)).unwrap();
        let issued = read(&kept(&format!("{kind}-record.xml"))).unwrap();
        let unsigned = read_voucher(kept(&format!("{kind}.xml")).as_bytes()).unwrap();
        assert_eq!(issued.voucher, unsigned, "{kind}");
        assert_eq!(issued.issuer, an_issuer(), "{kind}");
        assert_eq!(issued.authorization_number, unsigned.numbered().access_key, "{kind}");
        assert_eq!(issued.authorized_at.timestamp().to_string(), "2026-10-27T17:55:15Z");
    }
}

#[test]
fn every_extra_field_reads_back_even_those_of_the_same_name() {
    let extra = [("Obs", "uno"), ("Obs", "dos"), ("Email", "otro@x.ec"), ("RUC Proveedor", "1")];
    for kind in VoucherKind::ALL {
        let mut voucher = a_voucher(*kind);
        *voucher.extra_mut() =
            extra.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
        let issued = authorized(voucher.clone());
        assert_eq!(issued.voucher, voucher, "{kind}");
        assert_eq!(issued.issuer.system_provider_ruc.as_deref(), Some(RUC), "{kind}");
    }
}

#[test]
fn the_record_reads_back_as_the_voucher_it_holds() {
    let voucher = an_invoice();
    let issued = authorized(voucher.clone());
    let held = issued.voucher.priced().unwrap();
    assert_eq!(held.numbered.number(), "001-001-000000007");
    assert_eq!(held.payments, [paid(CASH, dec!(10.00)), paid(TRANSFER, dec!(3.30))]);
    assert_eq!(issued.issuer.ruc, RUC);
    assert_eq!(issued.issuer.system_provider_ruc.as_deref(), Some(RUC));
    assert_eq!(issued.authorization_number, voucher.numbered.access_key);
    assert_eq!(issued.total, dec!(13.30));
}

#[test]
fn the_record_reads_back_whether_its_issuer_is_a_popular_business() {
    let entrepreneur = Issuer { rimpe: true, ..an_issuer() };
    let popular = Issuer { popular_business: true, ..entrepreneur.clone() };
    for issuer in [an_issuer(), entrepreneur, popular] {
        assert_eq!(authorized_by(&an_invoice().into(), &issuer).issuer, issuer);
    }
}

#[test]
fn an_invoice_reads_its_tip_and_other_taxes_a_credit_note_no_tip() {
    for (kind, tip) in [(VoucherKind::Invoice, Some(dec!(0))), (VoucherKind::CreditNote, None)] {
        let issued = authorized(a_priced(kind));
        assert_eq!((issued.ice, issued.irbpnr, issued.tip), (dec!(0), dec!(0), tip));
    }
}

#[test]
fn a_payment_form_the_sri_does_not_list_is_refused() {
    let document = String::from_utf8(signed(an_invoice())).unwrap();
    let unlisted = document.replace("<formaPago>01<", "<formaPago>05<");
    assert!(matches!(read_voucher(unlisted.as_bytes()), Err(Error::VoucherInvalid(_))));
}

#[test]
fn a_record_with_no_voucher_inside_is_refused() {
    for inside in ["<retencion/>", "", "no es xml"] {
        let record =
            format!("<autorizacion><comprobante><![CDATA[{inside}]]></comprobante></autorizacion>");
        assert!(matches!(read(&record), Err(Error::VoucherInvalid(_))), "{inside}");
    }
}

#[test]
fn a_voucher_another_signer_wrote_reads_to_its_total() {
    for (name, kind, total) in [
        ("invoice.xml", VoucherKind::Invoice, dec!(44.56)),
        ("credit-note.xml", VoucherKind::CreditNote, dec!(115.00)),
        ("debit-note.xml", VoucherKind::DebitNote, dec!(18.66)),
    ] {
        let voucher = read_voucher(elsewhere(name).as_bytes()).unwrap();
        let held = voucher.priced().unwrap();
        assert_eq!((held.numbered.kind, held.total()), (kind, total));
    }
}

#[test]
fn a_debit_note_reason_that_no_taxed_base_takes_reads_untaxed() {
    let voucher = read_voucher(elsewhere("debit-note.xml").as_bytes()).unwrap();
    let lines: Vec<_> = voucher
        .priced()
        .unwrap()
        .lines
        .iter()
        .map(|line| (line.description.as_str(), line.rate_code.as_str(), line.vat))
        .collect();
    assert_eq!(lines, [("INTERESES", "0", dec!(0)), ("GASTO DE COBRANZA", "4", dec!(2.35))]);
}

#[test]
fn a_debit_note_whose_reasons_cannot_fill_its_taxed_bases_is_refused() {
    let document = String::from_utf8(signed(a_priced(VoucherKind::DebitNote))).unwrap();
    let base = |amount: &str| format!("<baseImponible>{amount}</baseImponible>");
    let unfilled = document.replace(&base("10.00"), &base("12.00"));
    let refused = read_voucher(unfilled.as_bytes()).unwrap_err();
    assert!(refused.to_string().contains("taxed bases"), "{refused}");
}

fn a_debit_note_with(reason: &str, count: usize) -> String {
    let document = String::from_utf8(signed(a_priced(VoucherKind::DebitNote))).unwrap();
    let start = document.find("<motivos>").unwrap() + "<motivos>".len();
    let end = document.find("</motivos>").unwrap();
    let written = format!("<motivo><razon>Mora</razon><valor>{reason}</valor></motivo>");
    format!("{}{}{}", &document[..start], written.repeat(count), &document[end..])
}

#[test]
fn a_debit_note_of_many_reasons_reads_or_is_refused_without_delay() {
    let read = read_voucher(a_debit_note_with("0.01", 1_330).as_bytes()).unwrap();
    let lines = &read.priced().unwrap().lines;
    assert_eq!(lines.iter().filter(|line| line.rate_code == "4").count(), 1_000);
    assert_eq!(read.priced().unwrap().vat(), dec!(1.50));
    for (reason, count) in [("0.37", 60), ("0.03", 40_000)] {
        assert!(read_voucher(a_debit_note_with(reason, count).as_bytes()).is_err(), "{reason}");
    }
}

#[test]
fn an_amount_no_voucher_carries_is_refused() {
    let document = String::from_utf8(signed(an_invoice())).unwrap();
    let huge = document.replace(">8.70<", &format!(">{}<", "9".repeat(28)));
    assert!(matches!(read_voucher(huge.as_bytes()), Err(Error::VoucherInvalid(_))));
}

#[test]
fn an_old_withholding_gathers_its_retentions_by_the_document_each_names() {
    let written = elsewhere("withholding-1.0.0.xml");
    let start = written.find("<impuesto>").unwrap();
    let end = written.find("</impuesto>").unwrap() + "</impuesto>".len();
    let first = &written[start..end];
    let number = "<numDocSustento>";
    let at = first.find(number).unwrap() + number.len();
    let other = format!("{}001001000000002{}", &first[..at], &first[at + 15..]);
    let document = format!("{}{first}{first}{other}{}", &written[..start], &written[end..]);
    let voucher = read_voucher(document.as_bytes()).unwrap();
    let AnyVoucher::Withholding(withholding) = &voucher else { panic!("a withholding") };
    let Withholding { documents, .. } = withholding;
    let [sold, later] = &documents[..] else { panic!("two documents") };
    let named = Reference {
        document_code: "01".into(),
        number: "001-001-000000001".into(),
        issued_on: date(2023, 7, 21),
        authorization: None,
    };
    assert_eq!(sold.document, named);
    assert_eq!(later.document.number, "001-001-000000002");
    let retentions: Vec<_> =
        sold.retentions.iter().map(|held| (held.tax, held.code.as_str(), held.withheld)).collect();
    assert_eq!(retentions, [(RetentionTax::Income, "1", dec!(10.00)); 2]);
    assert_eq!(withholding.withheld(), dec!(30.00));
}
