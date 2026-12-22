use eqinvoice::{Decimal, Error, RetentionTax, Voucher, price_line, tax_on, withhold};
use rust_decimal::dec;

use crate::builders::{an_invoice, priced, signed};

#[test]
fn the_subtotal_and_the_iva_round_to_the_cent_with_halves_up() {
    let line = price_line("1", "Desarrollo", dec!(3), dec!(0.335), "4", dec!(0)).unwrap();
    assert_eq!((line.subtotal, line.vat), (dec!(1.01), dec!(0.15)));
}

#[test]
fn the_discount_comes_off_before_the_iva() {
    let line = price_line("1", "Desarrollo", dec!(1), dec!(500), "4", dec!(100)).unwrap();
    assert_eq!((line.subtotal, line.vat, line.rate_percentage), (dec!(400), dec!(60), dec!(15)));
}

#[test]
fn an_exempt_line_carries_no_iva() {
    let line = price_line("1", "Consulta", dec!(2), dec!(12.50), "7", dec!(0)).unwrap();
    assert_eq!((line.subtotal, line.vat), (dec!(25), dec!(0)));
}

#[test]
fn an_amount_no_voucher_carries_is_refused() {
    let most = Decimal::MAX;
    for (quantity, price, discount) in [
        (most, dec!(1), dec!(0)),
        (dec!(1), most, dec!(0)),
        (dec!(1), dec!(1), -most),
        (dec!(99_999_999_999), dec!(99_999_999_999), dec!(0)),
    ] {
        assert!(price_line("1", "Desarrollo", quantity, price, "4", discount).is_err());
    }
    assert!(tax_on(most, "4").is_err());
    assert!(withhold(RetentionTax::Income, "303", most, Some(dec!(1))).is_err());
    assert!(withhold(RetentionTax::Income, "303", dec!(1), Some(most)).is_err());
}

#[test]
fn a_rate_the_sri_does_not_have_is_refused() {
    let refused = price_line("1", "Desarrollo", dec!(1), dec!(1), "99", dec!(0));
    assert!(matches!(refused, Err(Error::VoucherInvalid(_))));
}

#[test]
fn a_priced_line_satisfies_the_sris_schema() {
    signed(Voucher { lines: vec![priced("1", "Desarrollo", dec!(500), "4")], ..an_invoice() });
}

#[test]
fn a_base_takes_the_iva_of_its_rate_to_the_cent() {
    let taxed = tax_on(dec!(33.335), "4").unwrap();
    assert_eq!((taxed.base, taxed.vat, taxed.rate), (dec!(33.34), dec!(5.00), dec!(15)));
}

#[test]
fn an_iva_retention_takes_its_percentage_from_the_sris_code() {
    let retention = withhold(RetentionTax::Vat, "2", dec!(15), None).unwrap();
    assert_eq!((retention.percentage, retention.withheld), (dec!(70), dec!(10.50)));
    assert!(withhold(RetentionTax::Vat, "2", dec!(15), Some(dec!(70))).is_ok());
    assert!(withhold(RetentionTax::Vat, "2", dec!(15), Some(dec!(30))).is_err());
    assert!(withhold(RetentionTax::Vat, "99", dec!(15), None).is_err());
}

#[test]
fn an_income_retention_brings_its_percentage() {
    let retention = withhold(RetentionTax::Income, "312", dec!(200), Some(dec!(1.75))).unwrap();
    assert_eq!(retention.withheld, dec!(3.50));
    assert!(withhold(RetentionTax::Income, "312", dec!(200), None).is_err());
}
