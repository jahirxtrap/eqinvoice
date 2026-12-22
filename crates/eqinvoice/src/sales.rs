use indexmap::IndexMap;
use jiff::civil::Date;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::errors::{Result, invalid};
use crate::model::{AnyVoucher, Voucher, VoucherKind};
#[cfg(feature = "schema")]
use crate::shapes::Day;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RateSales {
    pub code: String,
    pub rate: Decimal,
    pub gross: Decimal,
    pub net: Decimal,
    pub vat: Decimal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PeriodSales {
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub since: Date,
    #[cfg_attr(feature = "schema", schemars(with = "Day"))]
    pub until: Date,
    pub invoices: u64,
    pub credit_notes: u64,
    pub rates: Vec<RateSales>,
    pub vat: Decimal,
    pub debit_notes: u64,
}

fn in_period(voucher: &AnyVoucher, since: Date, until: Date) -> bool {
    (since..=until).contains(&voucher.numbered().issued_on)
}

fn ordered(since: Date, until: Date) -> Result<()> {
    if since > until {
        return Err(invalid(format!("The period starts on {since}, after it ends on {until}")));
    }
    Ok(())
}

/// The vouchers issued from one day to the other, both included.
pub fn issued_between(
    vouchers: impl IntoIterator<Item = AnyVoucher>,
    since: Date,
    until: Date,
) -> Result<Vec<AnyVoucher>> {
    ordered(since, until)?;
    Ok(vouchers.into_iter().filter(|voucher| in_period(voucher, since, until)).collect())
}

/// Whether a voucher adds to the sales or offsets them; None for one that is no sale.
fn adds(voucher: &Voucher) -> Option<bool> {
    match voucher.numbered.kind {
        VoucherKind::Invoice | VoucherKind::DebitNote => Some(true),
        VoucherKind::CreditNote => Some(false),
        _ => None,
    }
}

/// Invoices and debit notes add up, credit notes offset them; other kinds are no sales.
pub fn period_sales<'a>(
    vouchers: impl IntoIterator<Item = &'a AnyVoucher>,
    since: Date,
    until: Date,
) -> Result<PeriodSales> {
    ordered(since, until)?;
    let mut rates: IndexMap<String, RateSales> = IndexMap::new();
    let (mut invoices, mut credit_notes, mut debit_notes) = (0, 0, 0);
    for voucher in vouchers.into_iter().filter(|voucher| in_period(voucher, since, until)) {
        let Some((voucher, adds)) =
            voucher.priced().and_then(|voucher| Some((voucher, adds(voucher)?)))
        else {
            continue;
        };
        match voucher.numbered.kind {
            VoucherKind::Invoice => invoices += 1,
            VoucherKind::DebitNote => debit_notes += 1,
            _ => credit_notes += 1,
        }
        for group in voucher.tax_groups() {
            let held = rates.entry(group.code.clone()).or_insert_with(|| RateSales {
                code: group.code,
                rate: group.rate,
                gross: Decimal::ZERO,
                net: Decimal::ZERO,
                vat: Decimal::ZERO,
            });
            if adds {
                held.gross += group.base;
                held.net += group.base;
                held.vat += group.vat;
            } else {
                held.net -= group.base;
                held.vat -= group.vat;
            }
        }
    }
    Ok(PeriodSales {
        since,
        until,
        invoices,
        credit_notes,
        vat: rates.values().map(|rate| rate.vat).sum(),
        rates: rates.into_values().collect(),
        debit_notes,
    })
}
