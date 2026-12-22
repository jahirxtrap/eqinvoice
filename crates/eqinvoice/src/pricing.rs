use rust_decimal::Decimal;

use crate::amount::{admitted, cents, share};
use crate::errors::{Result, invalid};
use crate::model::{Line, Retention, RetentionTax, TaxGroup};
use crate::protocol::{VAT_RATES, VAT_RETENTION_RATES, listed};

fn vat_rate(rate_code: &str) -> Result<Decimal> {
    listed(VAT_RATES, rate_code)
        .ok_or_else(|| invalid(format!("The SRI has no IVA rate with the code '{rate_code}'")))
}

/// A line with its subtotal and its IVA worked out to the cent.
pub fn price_line(
    code: &str,
    description: &str,
    quantity: Decimal,
    unit_price: Decimal,
    rate_code: &str,
    discount: Decimal,
) -> Result<Line> {
    let rate = vat_rate(rate_code)?;
    let gross = admitted(quantity)? * admitted(unit_price)?;
    let subtotal = cents(admitted(gross - admitted(discount)?)?);
    Ok(Line {
        code: code.to_owned(),
        description: description.to_owned(),
        quantity,
        unit_price,
        discount,
        subtotal,
        vat: share(subtotal, rate),
        rate_code: rate_code.to_owned(),
        rate_percentage: rate,
    })
}

/// A base with the IVA of its rate, to the cent.
pub fn tax_on(base: Decimal, rate_code: &str) -> Result<TaxGroup> {
    let (rate, base) = (vat_rate(rate_code)?, admitted(base)?);
    Ok(TaxGroup { code: rate_code.to_owned(), base: cents(base), vat: share(base, rate), rate })
}

/// An IVA retention takes its percentage from the SRI's code; income and ISD bring theirs.
pub fn withhold(
    tax: RetentionTax,
    code: &str,
    base: Decimal,
    percentage: Option<Decimal>,
) -> Result<Retention> {
    let percentage = if tax == RetentionTax::Vat {
        match (listed(VAT_RETENTION_RATES, code), percentage) {
            (Some(rate), None) => rate,
            (Some(rate), Some(asked)) if asked == rate => rate,
            (_, asked) => {
                let asked = asked.map_or(String::new(), |asked| format!(" of {asked}%"));
                return Err(invalid(format!(
                    "{code} is no IVA retention{asked} in the SRI's table"
                )));
            }
        }
    } else {
        percentage.ok_or_else(|| {
            let name = tax.variant().to_lowercase();
            invalid(format!("An {name} retention needs its percentage"))
        })?
    };
    let withheld = admitted(share(admitted(base)?, admitted(percentage)?))?;
    Ok(Retention { tax, code: code.to_owned(), base: cents(base), percentage, withheld })
}
