use rust_decimal::{Decimal, RoundingStrategy, dec};

use crate::errors::{Result, invalid};

pub(crate) const HUNDRED: Decimal = Decimal::ONE_HUNDRED;
/// Past any amount the SRI's schemas take, and within what multiplies and adds up exactly.
const MOST: Decimal = dec!(100_000_000_000_000);
const CENT_PLACES: u32 = 2;
const EXACT_PLACES: u32 = 6;

/// The amount, refused when no voucher could carry it.
pub fn admitted(amount: Decimal) -> Result<Decimal> {
    if amount.abs() < MOST {
        return Ok(amount);
    }
    Err(invalid(format!("{amount} is more than a voucher carries")))
}

/// The amount to the cent, halves rounded away from zero.
pub fn cents(amount: Decimal) -> Decimal {
    let mut rounded =
        amount.round_dp_with_strategy(CENT_PLACES, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(CENT_PLACES);
    rounded
}

/// The amount written with that many decimals, halves rounded to even.
pub(crate) fn fixed(amount: Decimal, places: u32) -> String {
    let mut rounded = amount.round_dp(places);
    rounded.rescale(places);
    rounded.to_string()
}

pub(crate) fn money(amount: Decimal) -> String {
    fixed(amount, CENT_PLACES)
}

pub(crate) fn exact(amount: Decimal) -> String {
    fixed(amount, EXACT_PLACES)
}

/// The amount without the zeros that say nothing.
pub(crate) fn plain(amount: Decimal) -> String {
    amount.normalize().to_string()
}

pub(crate) fn share(base: Decimal, percentage: Decimal) -> Decimal {
    cents(base * percentage / HUNDRED)
}

#[cfg(test)]
mod tests {
    use rust_decimal::dec;

    use super::*;

    #[test]
    fn cents_round_halves_up_and_keep_their_two_places() {
        assert_eq!(cents(dec!(1.005)).to_string(), "1.01");
        assert_eq!(cents(dec!(-1.005)).to_string(), "-1.01");
        assert_eq!(cents(dec!(500)).to_string(), "500.00");
    }

    #[test]
    fn what_is_written_rounds_halves_to_even() {
        assert_eq!(money(dec!(0.125)), "0.12");
        assert_eq!(money(dec!(0.135)), "0.14");
        assert_eq!(exact(dec!(4.347826)), "4.347826");
        assert_eq!(exact(dec!(2)), "2.000000");
        assert_eq!(plain(dec!(1.750)), "1.75");
        assert_eq!(plain(dec!(100.00)), "100");
    }
}
