use jiff::civil::Date;
use rust_decimal::Decimal;

use super::codes::{Bars, Qr};
use super::flow::{Align, Block, Cell, Paragraph, Table, inset};
use super::labels::{Labels, named, rated};
use super::logo::Logo;
use crate::amount::{fixed, money, plain};
use crate::document::{day, fiscal_period, issuer_legend};
use crate::errors::Result;
use crate::model::{
    AnyVoucher, Buyer, GuideItem, Issued, Modified, Payment, Recipient, RemissionGuide, Voucher,
    VoucherKind, Withholding,
};
use crate::protocol::{EMAIL_FIELD, SYSTEM_PROVIDER_FIELD, clock, party_shown};

const MM: f64 = 72.0 / 25.4;
pub(super) const PAGE_SIZE: (f64, f64) = (210.0 * MM, 297.0 * MM);
pub(super) const PAGE_MARGIN: f64 = 12.0 * MM;
const GAP: f64 = 4.0 * MM;
const BODY: f64 = 8.0;
const LEAD: f64 = 10.0;
const TITLE: f64 = 13.0;
const LOGO_HEIGHT: f64 = 16.0 * MM;
const BARCODE_HEIGHT: f64 = 12.0 * MM;
const DETAIL_SHARES: &[f64] = &[0.14, 0.1, 0.38, 0.14, 0.11, 0.13];
const DETAIL_COLUMNS: [&str; 6] =
    ["code", "quantity", "description", "unitPrice", "discount", "total"];
const DETAIL_AMOUNTS: usize = 3;
const CHARGE_SHARES: &[f64] = &[0.76, 0.24];
const ITEM_SHARES: &[f64] = &[0.12, 0.52, 0.18, 0.18];
const ITEM_COLUMNS: [&str; 4] = ["quantity", "description", "code", "extraCode"];
const RETENTION_SHARES: &[f64] = &[0.13, 0.16, 0.11, 0.1, 0.1, 0.14, 0.12, 0.14];
const RETENTION_COLUMNS: [&str; 8] =
    ["document", "number", "issuedOn", "fiscalYear", "tax", "base", "percentage", "withheld"];
const RETENTION_AMOUNTS: usize = 5;
const EXTRA_SHARES: &[f64] = &[0.3, 0.7];
const PAYMENT_SHARES: &[f64] = &[0.76, 0.24];
const TOTAL_SHARES: &[f64] = &[0.64, 0.36];
const FOOT_SHARE: f64 = 0.58;
const BUYER_SHARE: f64 = 0.62;
const UNRATED: [&str; 3] = ["0", "6", "7"];
const SEPARATOR: &str = " • ";
const INSTANT: &str = "%d/%m/%Y %H:%M:%S";
const CENT_PLACES: u32 = 2;
const PRICE_PLACES: u32 = 6;

pub(super) const TICKET_WIDTH: f64 = 80.0 * MM;
pub(super) const TICKET_MARGIN: f64 = 4.0 * MM;
const TICKET_LOGO_HEIGHT: f64 = 11.0 * MM;
const TICKET_TITLE: f64 = 11.0;
const TICKET_QR: f64 = 28.0 * MM;
const TICKET_SHARES: &[f64] = &[0.72, 0.28];
const TICKET_TAIL: f64 = 8.0 * MM;
const TICKET_PADDING: f64 = 3.0;

fn text(value: &str) -> Paragraph {
    Paragraph::new(value, BODY)
}

fn field(label: &str, value: &str) -> Paragraph {
    Paragraph::field(label, value, BODY)
}

fn figure(value: &str) -> Paragraph {
    text(value).aligned(Align::Right)
}

fn quantity(amount: Decimal) -> String {
    if amount.fract().is_zero() { plain(amount) } else { fixed(amount, CENT_PLACES) }
}

/// A price with the decimals it needs, two at least.
fn unit_price(amount: Decimal) -> String {
    let exact = amount.round_dp(PRICE_PLACES).normalize();
    fixed(exact, exact.scale().max(CENT_PLACES))
}

fn parted(width: f64, shares: &[f64]) -> Vec<f64> {
    shares.iter().map(|share| width * share).collect()
}

fn dated(on: Date) -> String {
    day(on)
}

/// The fields two by two in one box, each group opening its own row.
fn pairs(groups: Vec<Vec<Paragraph>>, width: f64) -> Table {
    let mut rows = Vec::new();
    for group in groups {
        let mut fields = group.into_iter().peekable();
        while let Some(first) = fields.next() {
            rows.push(vec![first.into(), fields.next().map_or_else(Cell::default, Cell::from)]);
        }
    }
    Table::boxed(rows, vec![width * BUYER_SHARE, width * (1.0 - BUYER_SHARE)])
}

/// A titled grid whose last columns, from `amounts` on, are figures.
fn grid(header: Vec<&str>, rows: Vec<Vec<String>>, widths: Vec<f64>, amounts: usize) -> Table {
    let aligned = |column: usize| {
        if column >= amounts { Align::Right } else { Align::Left }
    };
    let titles = header.iter().enumerate();
    let titles = titles.map(|(at, name)| text(name).bold().aligned(aligned(at)).into()).collect();
    let mut body = vec![titles];
    body.extend(rows.into_iter().map(|row| {
        let cells = row.iter().enumerate();
        cells.map(|(at, value)| text(value).aligned(aligned(at)).into()).collect()
    }));
    let last = body.len() - 1;
    Table::boxed(body, widths).divided(last).underlined(0)
}

/// One issued voucher and the words it is printed with.
pub(super) struct Sheet<'a> {
    pub issued: &'a Issued,
    pub words: &'a Labels,
    pub logo: Option<&'a Logo>,
}

impl Sheet<'_> {
    fn voucher(&self) -> &AnyVoucher {
        &self.issued.voucher
    }

    fn kind_name(&self) -> &str {
        named(&self.words.documents, self.voucher().kind().code())
    }

    pub fn title(&self) -> String {
        format!("{} {}", self.kind_name(), self.voucher().number())
    }

    fn numbered_line(&self) -> String {
        format!("{} {}", self.words.number, self.voucher().number())
    }

    fn keeps_accounts(&self) -> &str {
        if self.issued.issuer.keeps_accounts { &self.words.yes } else { &self.words.no }
    }

    fn authorized_at(&self) -> String {
        let held = self.issued.authorized_at.timestamp().to_zoned_datetime(clock());
        held.strftime(INSTANT).to_string()
    }

    fn environment(&self) -> &str {
        named(&self.words.environments, self.voucher().numbered().environment.code())
    }

    fn document_name(&self, code: &str, number: &str) -> String {
        format!("{} {number}", named(&self.words.document_codes, code))
    }

    fn issuer_box(&self, width: f64) -> Table {
        let (issuer, words) = (&self.issued.issuer, self.words);
        let mut lines = vec![Paragraph::new(&issuer.legal_name, LEAD).bold()];
        lines.extend(present(&issuer.trade_name).map(|name| text(name).bold()));
        lines.push(field(&words.head_office, &issuer.head_office_address));
        lines.push(field(&words.branch, &self.voucher().numbered().establishment_address));
        lines.extend(
            present(&issuer.special_taxpayer).map(|held| field(&words.special_taxpayer, held)),
        );
        lines.push(field(&words.keeps_accounts, self.keeps_accounts()));
        lines.extend(
            present(&issuer.withholding_agent).map(|held| field(&words.withholding_agent, held)),
        );
        lines.extend(issuer_legend(issuer).map(|legend| text(legend).bold()));
        Table::boxed(lines.into_iter().map(|line| vec![line.into()]).collect(), vec![width])
    }

    fn voucher_box(&self, width: f64) -> Result<Table> {
        let words = self.words;
        let access_key = &self.voucher().numbered().access_key;
        let mut rows: Vec<Vec<Cell>> = [
            Paragraph::field(&words.ruc, &self.issued.issuer.ruc, LEAD),
            Paragraph::new(self.kind_name(), TITLE).bold(),
            Paragraph::new(&self.numbered_line(), LEAD).bold(),
            text(&words.authorization_number).bold(),
            text(&self.issued.authorization_number),
            field(&words.authorized_at, &self.authorized_at()),
            field(&words.environment, self.environment()),
            field(&words.emission, &words.normal_emission),
            text(&words.access_key).bold(),
        ]
        .into_iter()
        .map(|line| vec![line.into()])
        .collect();
        rows.push(vec![Cell::centred(Bars::new(access_key, BARCODE_HEIGHT)?)]);
        rows.push(vec![text(access_key).aligned(Align::Center).into()]);
        Ok(Table::boxed(rows, vec![width]))
    }

    fn head(&self, width: f64) -> Result<Table> {
        let column = (width - GAP) / 2.0;
        let mut left = Vec::new();
        if let Some(logo) = self.logo {
            left.extend([Block::Logo(logo.drawn(LOGO_HEIGHT, false)?), Block::Space(GAP)]);
        }
        let above: f64 = left.iter().map(|block| block.height(column)).sum();
        let voucher = self.voucher_box(column)?;
        let issuer = self.issuer_box(column).at_least(voucher.height() - above);
        let voucher = voucher.at_least(above + issuer.height());
        left.push(issuer.into());
        Ok(Table::bare(
            vec![vec![Cell::stack(left), Cell::default(), voucher.into()]],
            vec![column, GAP, column],
        ))
    }

    fn party_fields(&self, party: &Buyer, name: &str, identification: &str) -> Vec<Paragraph> {
        let (shown, code) =
            party_shown(party.kind, party.name.as_deref(), party.identification.as_deref());
        vec![field(name, shown), field(identification, code)]
    }

    fn buyer_fields(&self, voucher: &Voucher) -> Vec<Paragraph> {
        let words = self.words;
        let mut fields = self.party_fields(&voucher.buyer, &words.buyer_name, &words.buyer_id);
        fields.push(field(&words.issued_on, &dated(voucher.numbered.issued_on)));
        fields.extend(present(&voucher.buyer.address).map(|held| field(&words.address, held)));
        fields
    }

    fn modified_fields(&self, modified: &Modified) -> Vec<Paragraph> {
        let words = self.words;
        let invoice = VoucherKind::Invoice.document_code();
        let mut fields = vec![
            field(&words.modified, &self.document_name(invoice, &modified.number)),
            field(&words.modified_issued_on, &dated(modified.issued_on)),
        ];
        if !modified.reason.is_empty() {
            fields.push(field(&words.reason, &modified.reason));
        }
        fields
    }

    fn carrier_fields(&self, guide: &RemissionGuide) -> Vec<Paragraph> {
        let words = self.words;
        let mut fields = self.party_fields(&guide.carrier, &words.carrier_name, &words.carrier_id);
        fields.extend([
            field(&words.plate, &guide.plate),
            field(&words.departure, &guide.departure),
            field(&words.starts_on, &dated(guide.starts_on)),
            field(&words.ends_on, &dated(guide.ends_on)),
        ]);
        fields
    }

    fn recipient_fields(&self, recipient: &Recipient) -> Vec<Paragraph> {
        let words = self.words;
        let mut fields = Vec::new();
        if let Some(held) = &recipient.supporting {
            let name = self.document_name(&held.document_code, &held.number);
            fields.push(field(&words.supporting, &name));
            fields.push(field(&words.supporting_issued_on, &dated(held.issued_on)));
            fields.extend(
                present(&held.authorization)
                    .map(|number| field(&words.supporting_authorization, number)),
            );
        }
        fields.extend([
            field(&words.transfer_reason, &recipient.reason),
            field(&words.destination, &recipient.address),
            field(&words.recipient_id, &recipient.identification),
            field(&words.recipient_name, &recipient.name),
        ]);
        let optional = [
            (&words.customs_document, &recipient.customs_document),
            (&words.destination_establishment, &recipient.destination),
            (&words.route, &recipient.route),
        ];
        fields.extend(
            optional
                .into_iter()
                .filter_map(|(label, value)| present(value).map(|value| field(label, value))),
        );
        fields
    }

    fn subject_fields(&self, held: &Withholding) -> Vec<Paragraph> {
        let words = self.words;
        let mut fields = self.party_fields(&held.subject, &words.buyer_name, &words.buyer_id);
        fields.push(field(&words.issued_on, &dated(held.numbered.issued_on)));
        fields.push(field(&words.fiscal_period, &fiscal_period(held.fiscal_period)));
        fields
    }

    fn line_grid(&self, voucher: &Voucher, width: f64) -> Table {
        if voucher.numbered.kind == VoucherKind::DebitNote {
            let header = ["reason", "value"].map(|name| named(&self.words.charges, name)).to_vec();
            let rows = voucher
                .lines
                .iter()
                .map(|line| vec![line.description.clone(), money(line.subtotal)])
                .collect();
            return grid(header, rows, parted(width, CHARGE_SHARES), 1);
        }
        let header = DETAIL_COLUMNS.map(|name| named(&self.words.columns, name)).to_vec();
        let rows = voucher
            .lines
            .iter()
            .map(|line| {
                vec![
                    line.code.clone(),
                    quantity(line.quantity),
                    line.description.clone(),
                    unit_price(line.unit_price),
                    money(line.discount),
                    money(line.subtotal),
                ]
            })
            .collect();
        grid(header, rows, parted(width, DETAIL_SHARES), DETAIL_AMOUNTS)
    }

    fn item_grid(&self, recipient: &Recipient, width: f64) -> Table {
        let header = ITEM_COLUMNS.map(|name| named(&self.words.items, name)).to_vec();
        let rows = recipient
            .items
            .iter()
            .map(|item| {
                vec![
                    quantity(item.quantity),
                    described(item),
                    item.code.clone().unwrap_or_default(),
                    item.extra_code.clone().unwrap_or_default(),
                ]
            })
            .collect();
        grid(header, rows, parted(width, ITEM_SHARES), ITEM_COLUMNS.len())
    }

    /// Each retention with the document it stands on, in the order of its columns.
    fn retention_rows(&self, held: &Withholding) -> Vec<[String; 8]> {
        let period = fiscal_period(held.fiscal_period);
        let mut rows = Vec::new();
        for support in &held.documents {
            for retention in &support.retentions {
                rows.push([
                    named(&self.words.document_codes, &support.document.document_code).to_owned(),
                    support.document.number.clone(),
                    dated(support.document.issued_on),
                    period.clone(),
                    named(&self.words.retention_taxes, retention.tax.code()).to_owned(),
                    money(retention.base),
                    quantity(retention.percentage),
                    money(retention.withheld),
                ]);
            }
        }
        rows
    }

    fn retention_grid(&self, held: &Withholding, width: f64) -> Table {
        let header = RETENTION_COLUMNS.map(|name| named(&self.words.retentions, name)).to_vec();
        let rows = self.retention_rows(held).into_iter().map(Vec::from).collect();
        grid(header, rows, parted(width, RETENTION_SHARES), RETENTION_AMOUNTS)
    }

    fn total_rows(&self) -> Vec<Vec<Cell>> {
        let words = self.words;
        let total = |label: &str, total: Decimal| -> Vec<Cell> {
            vec![
                Paragraph::new(label, LEAD).bold().into(),
                Paragraph::new(&money(total), LEAD).bold().aligned(Align::Right).into(),
            ]
        };
        let voucher = match self.voucher() {
            AnyVoucher::Voucher(held) => held,
            AnyVoucher::Withholding(held) => {
                return vec![total(&words.withheld_total, held.withheld())];
            }
            AnyVoucher::RemissionGuide(_) => return Vec::new(),
        };
        let row = |label: &str, amount: Decimal| -> Vec<Cell> {
            vec![text(label).into(), figure(&money(amount)).into()]
        };
        let groups = voucher.tax_groups();
        let rated: Vec<_> = groups.iter().filter(|group| group.rate > Decimal::ZERO).collect();
        let unrated: Vec<_> = groups.iter().filter(|group| group.rate.is_zero()).collect();
        let base_of = |code: &str| {
            unrated.iter().find(|group| group.code == code).map_or(Decimal::ZERO, |held| held.base)
        };
        let others = unrated.iter().map(|group| group.code.as_str());
        let codes = UNRATED.into_iter().chain(others.filter(|code| !UNRATED.contains(code)));

        let mut rows = Vec::new();
        for group in &rated {
            rows.push(row(&rated_label(&words.subtotal_rated, group.rate), group.base));
        }
        for code in codes {
            let untaxed = named(&words.subtotal_unrated, UNRATED[0]);
            let label = words.subtotal_unrated.get(code).map_or(untaxed, String::as_str);
            rows.push(row(label, base_of(code)));
        }
        rows.push(row(&words.subtotal, voucher.subtotal()));
        rows.push(row(&words.discount, voucher.discount()));
        rows.push(row(&words.ice, self.issued.ice));
        for group in &rated {
            rows.push(row(&rated_label(&words.vat_rated, group.rate), group.vat));
        }
        rows.push(row(&words.irbpnr, self.issued.irbpnr));
        rows.extend(self.issued.tip.map(|tip| row(&words.tip, tip)));
        rows.push(total(&words.total, self.issued.total));
        rows
    }

    fn totals_box(&self, width: f64, shares: &[f64]) -> Option<Table> {
        let rows = self.total_rows();
        let last = rows.len().checked_sub(1)?;
        let table = Table::boxed(rows, parted(width, shares));
        Some(match last.checked_sub(1) {
            Some(before) => table.divided(before).underlined(before),
            None => table,
        })
    }

    fn extra_box(&self, width: f64) -> Table {
        let voucher = self.voucher();
        let own = voucher.extra().iter().map(|(name, value)| (name.as_str(), value.as_str()));
        let email = present(&voucher.party().email).map(|held| (EMAIL_FIELD, held));
        let provider = present(&self.issued.issuer.system_provider_ruc)
            .map(|held| (SYSTEM_PROVIDER_FIELD, held));
        let title = vec![text(&self.words.extra).bold().into(), Cell::default()];
        let fields = email.into_iter().chain(provider).chain(own);
        let rows: Vec<Vec<Cell>> = [title]
            .into_iter()
            .chain(fields.map(|(name, value)| vec![text(name).into(), text(value).into()]))
            .collect();
        let last = rows.len() - 1;
        Table::boxed(rows, parted(width, EXTRA_SHARES)).divided(last).titled()
    }

    fn payment_box(&self, width: f64) -> Option<Table> {
        let payments: Vec<Payment> = self.voucher().priced()?.payment_forms();
        if payments.is_empty() {
            return None;
        }
        let words = self.words;
        let mut rows: Vec<Vec<Cell>> =
            vec![vec![text(&words.payment_form).bold().into(), figure(&words.value).bold().into()]];
        rows.extend(payments.iter().map(|paid| {
            let code = paid.form.code();
            let name = words.payment_forms.get(code).map(String::as_str).unwrap_or_default();
            vec![text(&format!("{code} - {name}")).into(), figure(&money(paid.amount)).into()]
        }));
        let last = rows.len() - 1;
        Some(Table::boxed(rows, parted(width, PAYMENT_SHARES)).divided(last))
    }

    /// The extra fields and the payments beside the totals; fields no page holds so go below.
    fn foot(&self, width: f64) -> Vec<Block> {
        let side = (width - GAP) * FOOT_SHARE;
        let rest = width - GAP - side;
        let Some(totals) = self.totals_box(rest, TOTAL_SHARES) else {
            return vec![self.extra_box(width).into()];
        };
        let beside = |left: Vec<Block>, totals: Table| {
            let cells = vec![Cell::stack(left), Cell::default(), totals.into()];
            Block::from(Table::bare(vec![cells], vec![side, GAP, rest]))
        };
        let payment = self.payment_box(side);
        let below = payment.as_ref().map_or(0.0, |held| held.height() + GAP);
        let extra = self.extra_box(side);
        if extra.height() + below > PAGE_SIZE.1 - 2.0 * inset(PAGE_MARGIN) {
            let left = payment.into_iter().map(Block::from).collect();
            return vec![beside(left, totals), Block::Space(GAP), self.extra_box(width).into()];
        }
        let extra = extra.at_least(totals.height() - below);
        let totals = totals.at_least(extra.height() + below);
        let mut left: Vec<Block> = vec![extra.into()];
        if let Some(payment) = payment {
            left.extend([Block::Space(GAP), payment.into()]);
        }
        vec![beside(left, totals)]
    }

    fn body(&self, width: f64) -> Vec<Block> {
        match self.voucher() {
            AnyVoucher::RemissionGuide(guide) => {
                let mut flow = vec![pairs(vec![self.carrier_fields(guide)], width).into()];
                for recipient in &guide.recipients {
                    flow.extend([
                        Block::Space(GAP),
                        pairs(vec![self.recipient_fields(recipient)], width).into(),
                        Block::Space(GAP),
                        self.item_grid(recipient, width).into(),
                    ]);
                }
                flow
            }
            AnyVoucher::Withholding(held) => vec![
                pairs(vec![self.subject_fields(held)], width).into(),
                Block::Space(GAP),
                self.retention_grid(held, width).into(),
            ],
            AnyVoucher::Voucher(held) => {
                let modified = held.modified.as_ref().map(|held| self.modified_fields(held));
                let groups = [self.buyer_fields(held)].into_iter().chain(modified).collect();
                vec![
                    pairs(groups, width).into(),
                    Block::Space(GAP),
                    self.line_grid(held, width).into(),
                ]
            }
        }
    }

    pub fn page(&self) -> Result<Vec<Block>> {
        let width = PAGE_SIZE.0 - 2.0 * PAGE_MARGIN;
        let mut flow = vec![self.head(width)?.into(), Block::Space(GAP)];
        flow.extend(self.body(width));
        flow.push(Block::Space(GAP));
        flow.extend(self.foot(width));
        Ok(flow)
    }

    fn ticket_issuer(&self) -> Result<Vec<Block>> {
        let (issuer, words) = (&self.issued.issuer, self.words);
        let centred = |held: Paragraph| Block::from(held.aligned(Align::Center));
        let mut flow = Vec::new();
        if let Some(logo) = self.logo {
            flow.push(Block::Logo(logo.drawn(TICKET_LOGO_HEIGHT, true)?));
            flow.push(Block::Space(GAP / 2.0));
        }
        flow.push(centred(text(&issuer.legal_name).bold()));
        flow.extend(present(&issuer.trade_name).map(|name| centred(text(name))));
        flow.push(centred(field(&words.ruc, &issuer.ruc)));
        flow.push(Block::Space(GAP / 2.0));
        let branch = &self.voucher().numbered().establishment_address;
        flow.push(field(&words.head_office, &issuer.head_office_address).into());
        flow.push(field(&words.branch, branch).into());
        flow.push(field(&words.keeps_accounts, self.keeps_accounts()).into());
        let optional = [
            (&words.special_taxpayer, &issuer.special_taxpayer),
            (&words.withholding_agent, &issuer.withholding_agent),
        ];
        for (label, value) in optional {
            flow.extend(present(value).map(|value| field(label, value).into()));
        }
        flow.extend(issuer_legend(issuer).map(|legend| text(legend).bold().into()));
        Ok(flow)
    }

    fn ticket_voucher(&self) -> Result<Vec<Block>> {
        let words = self.words;
        let access_key = &self.voucher().numbered().access_key;
        let title = Paragraph::new(self.kind_name(), TICKET_TITLE).bold();
        Ok(vec![
            title.aligned(Align::Center).into(),
            text(&self.numbered_line()).bold().aligned(Align::Center).into(),
            Block::Space(GAP / 2.0),
            field(&words.environment, self.environment()).into(),
            field(&words.emission, &words.normal_emission).into(),
            field(&words.authorized_at, &self.authorized_at()).into(),
            text(&words.authorization_number).bold().into(),
            text(&self.issued.authorization_number).into(),
            text(&words.access_key).bold().into(),
            text(access_key).into(),
            Block::Space(GAP / 2.0),
            Block::Qr(Qr::new(access_key, TICKET_QR)?),
        ])
    }

    fn priced_entries(&self, voucher: &Voucher) -> Vec<Entry> {
        let discount = named(&self.words.columns, "discount");
        let described = |line: &crate::model::Line| {
            let mut priced =
                format!("{} x {}", quantity(line.quantity), unit_price(line.unit_price));
            if line.discount > Decimal::ZERO {
                priced = format!("{priced} - {discount} {}", money(line.discount));
            }
            [line.code.clone(), priced].join(SEPARATOR)
        };
        let charges = voucher.numbered.kind == VoucherKind::DebitNote;
        voucher
            .lines
            .iter()
            .map(|line| Entry {
                main: line.description.clone(),
                amount: money(line.subtotal),
                below: if charges { String::new() } else { described(line) },
            })
            .collect()
    }

    fn ticket_body(&self, width: f64) -> Vec<Block> {
        let words = self.words;
        let column = |name| named(&words.columns, name);
        let rule = || Block::from(Table::ruled(width, GAP));
        let listed = |fields: Vec<Paragraph>| fields.into_iter().map(Block::from);
        let mut flow: Vec<Block> = Vec::new();
        match self.voucher() {
            AnyVoucher::RemissionGuide(guide) => {
                flow.extend(listed(self.carrier_fields(guide)));
                for recipient in &guide.recipients {
                    let entries = recipient.items.iter().map(|item| Entry {
                        main: described(item),
                        amount: quantity(item.quantity),
                        below: item.code.clone().unwrap_or_default(),
                    });
                    flow.push(rule());
                    flow.extend(listed(self.recipient_fields(recipient)));
                    flow.push(Block::Space(GAP / 2.0));
                    let header = [column("description"), column("quantity")];
                    flow.push(ticket_list(header, entries.collect(), width).into());
                }
            }
            AnyVoucher::Withholding(held) => {
                let titles = |name| named(&words.retentions, name);
                let entries = self.retention_rows(held).into_iter().map(
                    |[document, number, _, _, tax, base, percentage, withheld]| Entry {
                        main: format!("{tax} {percentage}%{SEPARATOR}{document} {number}"),
                        amount: withheld,
                        below: format!("{} {base}", titles("base")),
                    },
                );
                flow.extend(listed(self.subject_fields(held)));
                flow.push(rule());
                let header = [titles("tax"), titles("withheld")];
                flow.push(ticket_list(header, entries.collect(), width).into());
            }
            AnyVoucher::Voucher(held) => {
                flow.extend(listed(self.buyer_fields(held)));
                if let Some(modified) = &held.modified {
                    flow.extend(listed(self.modified_fields(modified)));
                }
                flow.push(rule());
                let header = [column("description"), column("total")];
                flow.push(ticket_list(header, self.priced_entries(held), width).into());
            }
        }
        flow
    }

    /// The strip's blocks and the height it is cut at.
    pub fn ticket(&self) -> Result<(Vec<Block>, f64)> {
        let width = TICKET_WIDTH - 2.0 * inset(TICKET_MARGIN);
        let mut flow = self.ticket_issuer()?;
        flow.push(Table::ruled(width, GAP).into());
        flow.extend(self.ticket_voucher()?);
        flow.push(Table::ruled(width, GAP).into());
        flow.extend(self.ticket_body(width));
        flow.push(Block::Space(GAP));
        if let Some(totals) = self.totals_box(width, TICKET_SHARES) {
            flow.extend([totals.into(), Block::Space(GAP)]);
        }
        flow.push(self.extra_box(width).into());
        if let Some(payment) = self.payment_box(width) {
            flow.extend([Block::Space(GAP), payment.into()]);
        }
        let tall: f64 = flow.iter().map(|block| block.height(width)).sum();
        Ok((flow, tall + 2.0 * inset(TICKET_MARGIN) + TICKET_TAIL))
    }
}

/// A strip's entry: what it is, its amount and what is said under it.
struct Entry {
    main: String,
    amount: String,
    below: String,
}

fn ticket_list(header: [&str; 2], entries: Vec<Entry>, width: f64) -> Table {
    let mut rows: Vec<Vec<Cell>> =
        vec![vec![text(header[0]).bold().into(), figure(header[1]).bold().into()]];
    for entry in entries {
        rows.push(vec![text(&entry.main).into(), figure(&entry.amount).into()]);
        if !entry.below.is_empty() {
            rows.push(vec![text(&entry.below).faint().into(), Cell::default()]);
        }
    }
    Table::bare(rows, parted(width, TICKET_SHARES)).padded(TICKET_PADDING).underlined(0)
}

fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|held| !held.is_empty())
}

fn rated_label(template: &str, rate: Decimal) -> String {
    rated(template, &quantity(rate))
}

fn described(item: &GuideItem) -> String {
    let details = item.details.iter().map(|(name, value)| format!("{name}: {value}"));
    [item.description.clone()].into_iter().chain(details).collect::<Vec<_>>().join(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use rust_decimal::dec;

    use super::*;

    #[test]
    fn quantities_and_prices_show_only_the_decimals_they_need() {
        assert_eq!(quantity(dec!(2.000)), "2");
        assert_eq!(quantity(dec!(1.755)), "1.76");
        assert_eq!(unit_price(dec!(4.347826)), "4.347826");
        assert_eq!(unit_price(dec!(1.100000)), "1.10");
        assert_eq!(unit_price(dec!(500)), "500.00");
    }
}
