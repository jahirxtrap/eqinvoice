use std::collections::HashMap;
use std::fs;

use eqinvoice::{
    Buyer, Error, Issuer, Line, MOST_EXTRA_CHARACTERS, MOST_EXTRA_FIELDS, Voucher, VoucherKind,
    build, issuer_legend, read_voucher, rimpe_legend, sign_voucher, validate,
};
use jiff::Timestamp;
use roxmltree::Document;
use rust_decimal::dec;

use crate::builders::{
    CASH, RUC, TRANSFER, a_credential, a_line, a_priced, a_voucher, all, an_invoice, an_issuer,
    fixture, paid, signed, signed_by, text_at,
};

fn written(voucher: Voucher) -> String {
    String::from_utf8(signed(voucher)).unwrap()
}

#[test]
fn every_kind_satisfies_the_sris_schema() {
    for kind in VoucherKind::ALL {
        validate(*kind, &signed(a_voucher(*kind))).unwrap();
    }
}

#[test]
fn every_kind_is_written_tag_by_tag_as_the_documents_kept() {
    for kind in VoucherKind::ALL {
        let kept = fs::read(fixture(&format!("documents/{kind}.xml"))).unwrap();
        let voucher = read_voucher(&kept).unwrap();
        let built = build(&voucher, &an_issuer()).unwrap();
        assert_eq!(String::from_utf8(built), String::from_utf8(kept), "{kind}");
    }
}

#[test]
fn one_the_schema_would_refuse_never_leaves() {
    let long = Line { description: "x".repeat(301), ..a_line() };
    let voucher = Voucher { lines: vec![long], ..an_invoice() };
    let refused = sign_voucher(&voucher.into(), &an_issuer(), &a_credential(), Timestamp::now());
    assert!(matches!(refused, Err(Error::VoucherInvalid(_))));
}

#[test]
fn a_credit_note_names_the_invoice_it_modifies() {
    let voucher = Voucher { modified: None, ..a_priced(VoucherKind::CreditNote) };
    assert!(matches!(build(&voucher.into(), &an_issuer()), Err(Error::VoucherInvalid(_))));
}

#[test]
fn the_final_consumer_is_named_as_the_sri_names_it() {
    let text = written(Voucher { buyer: Buyer::final_consumer(), ..an_invoice() });
    let tree = Document::parse(&text).unwrap();
    let info = |tag: &str| text_at(tree.root_element(), &format!("infoFactura/{tag}"));
    assert_eq!(info("tipoIdentificacionComprador"), Some("07"));
    assert_eq!(info("identificacionComprador"), Some("9999999999999"));
    assert_eq!(info("razonSocialComprador"), Some("CONSUMIDOR FINAL"));
}

#[test]
fn the_payments_add_up_per_form() {
    let payments =
        vec![paid(TRANSFER, dec!(5.00)), paid(CASH, dec!(5.00)), paid(TRANSFER, dec!(3.30))];
    let text = written(Voucher { payments, ..an_invoice() });
    let tree = Document::parse(&text).unwrap();
    let forms: HashMap<_, _> = all(tree.root_element(), "pago")
        .map(|held| (text_at(held, "formaPago").unwrap(), text_at(held, "total").unwrap()))
        .collect();
    assert_eq!(forms, HashMap::from([("20", "8.30"), ("01", "5.00")]));
}

#[test]
fn each_rate_adds_up_its_own_base_and_tax() {
    let text = written(an_invoice());
    let tree = Document::parse(&text).unwrap();
    let groups: Vec<_> = all(tree.root_element(), "totalImpuesto")
        .map(|held| ["codigoPorcentaje", "baseImponible", "valor"].map(|tag| text_at(held, tag)))
        .collect();
    let expected = [["4", "8.70", "1.30"], ["0", "3.30", "0.00"]].map(|group| group.map(Some));
    assert_eq!(groups, expected);
    assert_eq!(text_at(tree.root_element(), "infoFactura/importeTotal"), Some("13.30"));
}

#[test]
fn the_email_and_the_system_provider_ride_in_the_extra_fields() {
    let text = written(an_invoice());
    let tree = Document::parse(&text).unwrap();
    let extra: Vec<_> = all(tree.root_element(), "campoAdicional")
        .map(|field| (field.attribute("nombre").unwrap(), field.text().unwrap()))
        .collect();
    assert_eq!(extra, [("Email", "ana@example.com"), ("RUC Proveedor", RUC)]);
}

fn own_fields(count: usize) -> Vec<(String, String)> {
    (0..count).map(|index| (format!("Campo {index}"), "valor".to_owned())).collect()
}

#[test]
fn every_kind_carries_its_own_fields_up_to_what_the_sri_takes() {
    let given = 2;
    for kind in VoucherKind::ALL {
        let mut voucher = a_voucher(*kind);
        *voucher.extra_mut() = own_fields(MOST_EXTRA_FIELDS - given);
        let text = String::from_utf8(signed(voucher.clone())).unwrap();
        let tree = Document::parse(&text).unwrap();
        assert_eq!(all(tree.root_element(), "campoAdicional").count(), MOST_EXTRA_FIELDS, "{kind}");
        *voucher.extra_mut() = own_fields(MOST_EXTRA_FIELDS - given + 1);
        let refused = build(&voucher, &an_issuer()).unwrap_err().to_string();
        assert!(refused.contains("16 extra fields"), "{kind}: {refused}");
    }
}

#[test]
fn an_extra_field_is_refused_by_name_when_the_sri_would_not_take_it() {
    let long = "ñ".repeat(MOST_EXTRA_CHARACTERS);
    for (name, value) in [("Orden", "OC-12"), (long.as_str(), long.as_str())] {
        let extra = vec![(name.to_owned(), value.to_owned())];
        signed(Voucher { extra, ..an_invoice() });
    }
    let longer = format!("{long}ñ");
    for (name, value) in [("Orden", ""), ("", "OC-12"), ("Orden", &longer), (&longer, "OC-12")] {
        let extra = vec![(name.to_owned(), value.to_owned())];
        let voucher = Voucher { extra, ..an_invoice() };
        let refused = build(&voucher.into(), &an_issuer()).unwrap_err().to_string();
        assert!(refused.contains(&format!("the extra field '{name}'")), "{refused}");
    }
}

#[test]
fn a_rimpe_taxpayer_carries_the_legend_its_schema_fixes() {
    let issuer = Issuer { rimpe: true, ..an_issuer() };
    let document = signed_by(&an_invoice().into(), &issuer);
    let text = String::from_utf8(document).unwrap();
    let tree = Document::parse(&text).unwrap();
    let legend = text_at(tree.root_element(), "infoTributaria/contribuyenteRimpe");
    assert_eq!(legend, Some(rimpe_legend()));
    assert!(rimpe_legend().starts_with("CONTRIBUYENTE"));
}

#[test]
fn a_popular_business_carries_the_legend_the_ficha_tecnica_requires() {
    let issuer = Issuer { rimpe: true, popular_business: true, ..an_issuer() };
    assert_eq!(issuer_legend(&issuer), Some("CONTRIBUYENTE NEGOCIO POPULAR - RÉGIMEN RIMPE"));
    assert_eq!(issuer_legend(&an_issuer()), None);
    for kind in VoucherKind::ALL {
        let text = String::from_utf8(signed_by(&a_voucher(*kind), &issuer)).unwrap();
        let tree = Document::parse(&text).unwrap();
        let legend = text_at(tree.root_element(), "infoTributaria/contribuyenteRimpe");
        assert_eq!(legend, issuer_legend(&issuer), "{kind}");
    }
}
