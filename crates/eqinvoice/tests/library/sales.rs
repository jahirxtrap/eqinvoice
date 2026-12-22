use eqinvoice::{AnyVoucher, Line, Voucher, VoucherKind, issued_between, period_sales};
use jiff::civil::{Date, date};
use rust_decimal::dec;

use crate::builders::{a_priced, a_voucher, priced};

const SINCE: Date = date(2026, 11, 1);
const UNTIL: Date = date(2026, 11, 30);

fn service() -> Line {
    priced("1", "Desarrollo", dec!(500), "4")
}

fn refund() -> Line {
    priced("1", "Desarrollo", dec!(100), "4")
}

fn sold(kind: VoucherKind, day: Date, lines: Vec<Line>) -> AnyVoucher {
    let mut voucher: AnyVoucher = Voucher { lines, ..a_priced(kind) }.into();
    voucher.numbered_mut().issued_on = day;
    voucher
}

#[test]
fn a_month_adds_up_its_vouchers_per_rate_and_credit_notes_offset_them() {
    let exempt = priced("2", "Capacitacion", dec!(80), "7");
    let vouchers = [
        sold(VoucherKind::Invoice, date(2026, 11, 20), vec![service(), exempt]),
        sold(VoucherKind::Invoice, date(2026, 11, 25), vec![service()]),
        sold(VoucherKind::CreditNote, date(2026, 11, 28), vec![refund()]),
        sold(VoucherKind::Invoice, date(2026, 12, 1), vec![service()]),
    ];
    let sales = period_sales(&vouchers, SINCE, UNTIL).unwrap();
    assert_eq!((sales.invoices, sales.credit_notes), (2, 1));
    let [taxed, exempt] = &sales.rates[..] else { panic!("two rates") };
    assert_eq!((taxed.code.as_str(), taxed.rate), ("4", dec!(15)));
    assert_eq!((taxed.gross, taxed.net, taxed.vat), (dec!(1000), dec!(900), dec!(135)));
    assert_eq!(exempt.code, "7");
    assert_eq!((exempt.gross, exempt.net, exempt.vat), (dec!(80), dec!(80), dec!(0)));
    assert_eq!(sales.vat, dec!(135));
    assert_eq!(issued_between(vouchers, SINCE, UNTIL).unwrap().len(), 3);
}

#[test]
fn a_period_without_vouchers_adds_up_to_nothing() {
    let sales = period_sales([], SINCE, UNTIL).unwrap();
    assert_eq!((sales.invoices, sales.credit_notes, sales.vat), (0, 0, dec!(0)));
    assert!(sales.rates.is_empty());
}

#[test]
fn a_period_that_ends_before_it_starts_is_refused() {
    assert!(period_sales([], UNTIL, SINCE).is_err());
    assert!(issued_between([], UNTIL, SINCE).is_err());
}

#[test]
fn a_debit_note_adds_to_the_sales_and_what_is_no_sale_stays_out() {
    let day = date(2026, 11, 20);
    let mut vouchers = vec![
        sold(VoucherKind::Invoice, day, vec![service()]),
        sold(VoucherKind::DebitNote, day, vec![refund()]),
        sold(VoucherKind::PurchaseSettlement, day, vec![service()]),
    ];
    for kind in [VoucherKind::RemissionGuide, VoucherKind::Withholding] {
        let mut voucher = a_voucher(kind);
        voucher.numbered_mut().issued_on = day;
        vouchers.push(voucher);
    }
    let sales = period_sales(&vouchers, SINCE, UNTIL).unwrap();
    assert_eq!((sales.invoices, sales.debit_notes, sales.credit_notes), (1, 1, 0));
    let [taxed] = &sales.rates[..] else { panic!("one rate") };
    assert_eq!((taxed.gross, taxed.net, taxed.vat), (dec!(600), dec!(600), dec!(90)));
}
