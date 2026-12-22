use jiff::Timestamp;
use jiff::civil::Date;

use crate::errors::{Result, invalid};
use crate::model::{Environment, VoucherKind, sequential_code};
use crate::protocol::{ACCESS_KEY_DATE, NORMAL_EMISSION, clock};

const WEIGHTS: [u32; 6] = [2, 3, 4, 5, 6, 7];
const MODULUS: u32 = 11;
const NUMERIC_CODES: u32 = 100_000_000;

/// The SRI's modulo 11 digit over a run of digits.
pub fn check_digit(digits: &str) -> Result<String> {
    let values: Option<Vec<u32>> = digits.chars().rev().map(|digit| digit.to_digit(10)).collect();
    let values = values.ok_or_else(|| invalid(format!("'{digits}' is not a run of digits")))?;
    let total: u32 = values.iter().zip(WEIGHTS.iter().cycle()).map(|(a, b)| a * b).sum();
    Ok(match MODULUS - total % MODULUS {
        MODULUS => "0".to_owned(),
        remainder if remainder == MODULUS - 1 => "1".to_owned(),
        remainder => remainder.to_string(),
    })
}

/// The clave de acceso, with a fresh numeric code and its check digit.
pub fn access_key(
    issued_on: Date,
    kind: VoucherKind,
    ruc: &str,
    environment: Environment,
    establishment: &str,
    point: &str,
    sequential: u64,
) -> Result<String> {
    let numeric = rand::random_range(0..NUMERIC_CODES);
    let body = format!(
        "{}{}{ruc}{}{establishment}{point}{}{numeric:08}{NORMAL_EMISSION}",
        issued_on.strftime(ACCESS_KEY_DATE),
        kind.document_code(),
        environment.sri_code(),
        sequential_code(sequential),
    );
    let digit = check_digit(&body)?;
    Ok(body + &digit)
}

/// The day it is on the SRI's clock.
pub fn issue_date(now: Timestamp) -> Date {
    now.to_zoned_datetime(clock()).date()
}
