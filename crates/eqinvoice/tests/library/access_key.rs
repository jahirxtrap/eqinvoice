use eqinvoice::{Environment, VoucherKind, access_key, check_digit, issue_date, voucher_number};
use jiff::Timestamp;
use jiff::civil::date;

use crate::builders::{ISSUED_ON, RUC};

const SRI_SAMPLE_KEY: &str = "0503201201176001321000110010030009900641234567814";

#[test]
fn a_number_is_written_as_the_sri_prints_it() {
    assert_eq!(voucher_number("001", "002", 15), "001-002-000000015");
}

#[test]
fn the_check_digit_is_the_one_the_sri_prints_in_its_own_example() {
    assert_eq!(check_digit(&SRI_SAMPLE_KEY[..48]).unwrap(), SRI_SAMPLE_KEY[48..]);
    assert!(check_digit("12a").is_err());
}

#[test]
fn it_is_forty_nine_digits_that_say_what_the_voucher_is() {
    let kind = VoucherKind::Invoice;
    let key = access_key(ISSUED_ON, kind, RUC, Environment::Production, "002", "001", 123).unwrap();
    assert!(key.len() == 49 && key.bytes().all(|digit| digit.is_ascii_digit()));
    assert_eq!(key[..39], format!("2710202601{RUC}2002001000000123"));
    assert_eq!(key[47..48], *"1");
    assert_eq!(check_digit(&key[..48]).unwrap(), key[48..]);
}

#[test]
fn a_credit_note_in_the_test_environment_is_coded_04_and_1() {
    let kind = VoucherKind::CreditNote;
    let key = access_key(ISSUED_ON, kind, RUC, Environment::Test, "001", "001", 1).unwrap();
    assert_eq!((&key[8..10], &key[23..24]), ("04", "1"));
}

#[test]
fn the_day_is_the_one_on_the_sris_clock() {
    let late: Timestamp = "2026-11-07T03:00:00Z".parse().unwrap();
    assert_eq!(issue_date(late), date(2026, 11, 6));
}
