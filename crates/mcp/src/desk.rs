use std::time::Duration;

use eqinvoice::ride::{Layout, render};
use eqinvoice::{
    AnyVoucher, Buyer, BuyerKind, Credential, EMAIL_FIELD, Environment, Error, Issuer,
    IssuerDetails, Line, Modified, Numbered, PaymentForm, Reception, Recipient, Reference,
    Registry, RemissionGuide, SIMULATED_SUBJECT, SYSTEM_PROVIDER_FIELD, SimulatedSri, Sri,
    SubjectType, SupportDocument, Taxpayer, Voucher, VoucherKind, Withholding, access_key,
    check_extra_field, issue_date, issued_between, period_sales, read, sign_voucher,
    simulated_credential,
};
use jiff::Timestamp;
use jiff::civil::Date;

use crate::book::{Book, Series};
use crate::errors::{Broken, Result, absent, refused};
use crate::model::{
    Draft, Extra, Filed, PendingVoucher, Previewed, Profile, SalesReport, Standing, StandingField,
    paid, unnumbered,
};

const SERIES_DIGITS: usize = 3;
const RUC_DIGITS: usize = 13;
const CEDULA_DIGITS: usize = 10;
const AUTHORIZATION_WAIT: Duration = Duration::from_secs(3);
const MICROSECONDS: i64 = 1_000;
/// How many numbers in a row a voucher passes over before it stays a draft.
pub const MOST_RENUMBERINGS: usize = 10;

type SriFor = Box<dyn Fn(Environment) -> Box<dyn Sri> + Send + Sync>;
type Signature = Box<dyn Fn() -> eqinvoice::Result<Credential> + Send + Sync>;

/// What the desk works with: its book, whom it asks and how it tells the time.
pub struct Desk {
    pub book: Book,
    pub registry: Box<dyn Registry + Send + Sync>,
    pub sri_for: SriFor,
    pub signature: Signature,
    pub clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    pub wait: Box<dyn Fn(Duration) + Send + Sync>,
}

/// What an issuer adds to what the registry says of it.
#[derive(Clone, Debug, Default)]
pub struct IssuerOptions {
    pub withholding_agent: Option<String>,
    pub special_taxpayer: Option<String>,
    pub system_provider_ruc: Option<String>,
}

/// A party as it asks to be kept in the book.
#[derive(Clone, Debug, Default)]
pub struct Party {
    pub identification: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub address: Option<String>,
    pub foreign: bool,
}

/// The road a guide covers: who carries it, from where and when.
#[derive(Clone, Debug)]
pub struct Journey {
    pub carrier: String,
    pub plate: String,
    pub departure: String,
    pub starts_on: Date,
    pub ends_on: Date,
}

/// The voucher under that sequential of its own point, issued now with a fresh access key.
fn sequenced(
    mut voucher: AnyVoucher,
    ruc: &str,
    sequential: u64,
    now: Timestamp,
) -> Result<AnyVoucher> {
    let held = voucher.numbered_mut();
    held.issued_on = issue_date(now);
    held.sequential = sequential;
    held.access_key = access_key(
        held.issued_on,
        held.kind,
        ruc,
        held.environment,
        &held.establishment,
        &held.point,
        sequential,
    )?;
    Ok(voucher)
}

/// The refusal for want of numbers, saying which draft waits; any other error as it came.
fn kept(broken: Broken, identifier: &str) -> Broken {
    match broken {
        Broken::NumbersTaken(taken) => {
            Broken::NumbersTaken(format!("{taken}; the draft {identifier} is kept to issue later"))
        }
        other => other,
    }
}

fn filled(voucher: &AnyVoucher) -> bool {
    match voucher {
        AnyVoucher::Voucher(held) => !held.lines.is_empty(),
        AnyVoucher::RemissionGuide(held) => {
            !held.recipients.is_empty() && held.recipients.iter().all(|to| !to.items.is_empty())
        }
        AnyVoucher::Withholding(held) => {
            !held.documents.is_empty()
                && held.documents.iter().all(|document| !document.retentions.is_empty())
        }
    }
}

fn same_name(one: &str, other: &str) -> bool {
    one.trim().to_lowercase() == other.trim().to_lowercase()
}

/// A text on one line, as it is printed.
fn on_one_line(text: &str) -> String {
    let lines: Vec<_> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    lines.join(" ")
}

/// A field on one line, refused under a name the voucher already gives.
fn own_field((name, value): (String, String)) -> Result<(String, String)> {
    let (name, value) = (on_one_line(&name), on_one_line(&value));
    for (taken, instead) in [
        (EMAIL_FIELD, "the client's email, which register_client keeps; name yours otherwise"),
        (SYSTEM_PROVIDER_FIELD, "the system_provider_ruc that configure_issuer takes"),
    ] {
        if same_name(&name, taken) {
            return Err(refused(format!("The extra field '{taken}' is {instead}")));
        }
    }
    check_extra_field(&name, &value)?;
    Ok((name, value))
}

fn buyer_kind(identification: &str) -> BuyerKind {
    let digits = identification.chars().all(|held| held.is_ascii_digit());
    match identification.len() {
        RUC_DIGITS if digits => BuyerKind::Ruc,
        CEDULA_DIGITS if digits => BuyerKind::Cedula,
        _ => BuyerKind::Passport,
    }
}

impl Desk {
    fn now(&self) -> Timestamp {
        let now = (self.clock)();
        let whole = now.as_nanosecond() / i128::from(MICROSECONDS) * i128::from(MICROSECONDS);
        Timestamp::from_nanosecond(whole).unwrap_or(now)
    }

    pub fn look_up(&self, ruc: &str) -> Result<Taxpayer> {
        self.registry.find(ruc)?.ok_or_else(|| {
            refused(format!("The SRI's registry holds no taxpayer with the RUC {ruc}"))
        })
    }

    fn active(&self, ruc: &str) -> Result<Taxpayer> {
        let taxpayer = self.look_up(ruc)?;
        if !taxpayer.active {
            let name = &taxpayer.legal_name;
            return Err(refused(format!("{ruc} ({name}) is not active in the SRI")));
        }
        Ok(taxpayer)
    }

    /// Without an establishment, the head office; its trade name unless it repeats the legal.
    pub fn configure(
        &self,
        ruc: &str,
        environment: Environment,
        establishment: Option<&str>,
        point: &str,
        options: IssuerOptions,
    ) -> Result<Profile> {
        if point.len() != SERIES_DIGITS || !point.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(refused(format!(
                "An emission point is {SERIES_DIGITS} digits, such as 001, not '{point}'"
            )));
        }
        let taxpayer = self.active(ruc)?;
        let asked = establishment.filter(|number| !number.is_empty());
        let office = match asked {
            Some(number) => taxpayer.establishment(number),
            None => taxpayer.head_office(),
        };
        let office = office.filter(|office| office.open).ok_or_else(|| {
            let which = asked.unwrap_or("as head office");
            refused(format!("{ruc} has no open establishment {which}"))
        })?;
        let issuer = taxpayer.issuer(IssuerDetails {
            trade_name: office.trade_name.clone().filter(|name| *name != taxpayer.legal_name),
            withholding_agent: options.withholding_agent,
            special_taxpayer: options.special_taxpayer,
            system_provider_ruc: options.system_provider_ruc,
        })?;
        let profile = Profile {
            issuer,
            environment,
            establishment: office.number.clone(),
            point: point.to_owned(),
            establishment_address: office.address.clone(),
        };
        self.book.keep_profile(&profile)?;
        Ok(profile)
    }

    pub fn profile(&self) -> Result<Profile> {
        self.book.profile()
    }

    /// A client named by the SRI's registry when it has a RUC, otherwise by the name given.
    pub fn register_client(&self, party: Party) -> Result<Buyer> {
        let kind =
            if party.foreign { BuyerKind::Foreign } else { buyer_kind(&party.identification) };
        let name = if kind == BuyerKind::Ruc {
            self.active(&party.identification)?.legal_name
        } else {
            party.name.filter(|name| !name.is_empty()).ok_or_else(|| {
                refused(
                    "Only a RUC is looked up in the SRI: any other identification needs its name",
                )
            })?
        };
        let buyer = Buyer {
            kind,
            identification: Some(party.identification),
            name: Some(name),
            email: party.email,
            address: party.address,
        };
        self.book.keep_client(&buyer)?;
        Ok(buyer)
    }

    pub fn clients(&self) -> Result<Vec<Buyer>> {
        self.book.clients()
    }

    pub fn forget_client(&self, identification: &str) -> Result<Vec<Buyer>> {
        self.book.forget_client(identification)?;
        self.book.clients()
    }

    fn numbered(
        &self,
        draft: &Draft,
        profile: &Profile,
        sequential: u64,
        now: Timestamp,
    ) -> Result<AnyVoucher> {
        let mut placed = draft.voucher.clone();
        let held = placed.numbered_mut();
        held.environment = profile.environment;
        held.establishment.clone_from(&profile.establishment);
        held.point.clone_from(&profile.point);
        held.establishment_address.clone_from(&profile.establishment_address);
        sequenced(placed, &profile.issuer.ruc, sequential, now)
    }

    fn upcoming(&self, draft: &Draft, profile: &Profile, now: Timestamp) -> Result<AnyVoucher> {
        let sequential = self.book.next_sequential(profile.series(draft.voucher.kind()))?;
        self.numbered(draft, profile, sequential, now)
    }

    fn print(&self, record: &str) -> Result<Vec<u8>> {
        Ok(render(&read(record)?, Layout::Page, self.book.logo()?.as_ref(), None)?)
    }

    /// The voucher signed and authorized in simulation, and printed with the issuer's logo.
    fn previewed(
        &self,
        voucher: &AnyVoucher,
        profile: &Profile,
        now: Timestamp,
    ) -> Result<Vec<u8>> {
        let sri = SimulatedSri::new(move || now);
        let credential = simulated_credential(SIMULATED_SUBJECT)?;
        sri.send(&sign_voucher(voucher, &profile.issuer, &credential, now)?)?;
        let answer = sri
            .authorize(&voucher.numbered().access_key)?
            .ok_or_else(|| refused("The simulated SRI did not authorize the preview"))?;
        self.print(&answer.record)
    }

    fn blank(&self, kind: VoucherKind) -> Numbered {
        unnumbered(kind, issue_date(self.now()))
    }

    /// The fields the book adds to new drafts, with the kinds that carry each.
    pub fn extra_fields(&self) -> Result<Vec<StandingField>> {
        self.book.extra_fields()
    }

    /// The field in the place of any other of its name; without kinds, every voucher carries it.
    pub fn keep_extra_field(&self, asked: StandingField) -> Result<Vec<StandingField>> {
        let (name, value) = own_field((asked.name, asked.value))?;
        let kinds = if asked.kinds.is_empty() { VoucherKind::ALL.to_vec() } else { asked.kinds };
        let field = StandingField { name, value, kinds };
        let mut held = self.book.extra_fields()?;
        match held.iter_mut().find(|other| same_name(&other.name, &field.name)) {
            Some(other) => *other = field,
            None => held.push(field),
        }
        self.book.keep_extra_fields(&held)?;
        Ok(held)
    }

    pub fn forget_extra_field(&self, name: &str) -> Result<Vec<StandingField>> {
        let mut held = self.book.extra_fields()?;
        let before = held.len();
        held.retain(|field| !same_name(&field.name, name));
        if held.len() == before {
            return Err(absent(format!("No extra field '{name}' in the book")));
        }
        self.book.keep_extra_fields(&held)?;
        Ok(held)
    }

    /// The voucher drafted with its own fields, then the book's that none of its own replaces.
    fn draft(&self, mut voucher: AnyVoucher, extra: Extra) -> Result<Previewed> {
        let kind = voucher.kind();
        let mut fields = extra.into_iter().map(own_field).collect::<Result<Extra>>()?;
        let own = fields.len();
        for standing in self.book.extra_fields()? {
            let replaced = fields[..own].iter().any(|(name, _)| same_name(name, &standing.name));
            if standing.kinds.contains(&kind) && !replaced {
                fields.push((standing.name, standing.value));
            }
        }
        *voucher.extra_mut() = fields;
        self.hold(voucher)
    }

    fn hold(&self, voucher: AnyVoucher) -> Result<Previewed> {
        if !filled(&voucher) {
            let kind = voucher.kind();
            return Err(refused(format!(
                "A {kind} needs its lines, its recipients' items or retentions"
            )));
        }
        let profile = self.book.profile()?;
        let now = self.now();
        let identifier = format!("{:08x}", rand::random::<u32>());
        let draft = Draft { identifier, voucher, created_at: now };
        let upcoming = self.upcoming(&draft, &profile, now)?;
        self.book.keep_draft(&draft, &self.previewed(&upcoming, &profile, now)?)?;
        let preview = self.book.preview(&draft.identifier)?;
        Ok(Previewed { draft, voucher: upcoming, preview })
    }

    fn invoice(&self, number: &str) -> Result<Voucher> {
        let environment = self.book.profile()?.environment;
        let filed = self.book.filed(environment, VoucherKind::Invoice, number)?;
        match filed.voucher {
            AnyVoucher::Voucher(held) if filed.standing == Standing::Authorized => Ok(held),
            _ => Err(refused(format!("The invoice {number} is not authorized"))),
        }
    }

    /// An authorized invoice of the book, as a guide names what it carries.
    pub fn reference(&self, invoice_number: &str) -> Result<Reference> {
        let invoice = self.invoice(invoice_number)?.numbered;
        Ok(Reference {
            document_code: VoucherKind::Invoice.document_code().to_owned(),
            number: invoice.number(),
            issued_on: invoice.issued_on,
            authorization: Some(invoice.access_key),
        })
    }

    fn priced(&self, kind: VoucherKind, buyer: Buyer, lines: Vec<Line>) -> Voucher {
        Voucher {
            numbered: self.blank(kind),
            buyer,
            lines,
            payments: Vec::new(),
            modified: None,
            extra: Vec::new(),
        }
    }

    pub fn draft_invoice(
        &self,
        client: &str,
        lines: Vec<Line>,
        form: PaymentForm,
        extra: Extra,
    ) -> Result<Previewed> {
        let voucher = self.priced(VoucherKind::Invoice, self.book.client(client)?, lines);
        self.draft(paid(voucher, form).into(), extra)
    }

    pub fn draft_purchase_settlement(
        &self,
        supplier: &str,
        lines: Vec<Line>,
        form: PaymentForm,
        extra: Extra,
    ) -> Result<Previewed> {
        let seller = self.book.client(supplier)?;
        let voucher = self.priced(VoucherKind::PurchaseSettlement, seller, lines);
        self.draft(paid(voucher, form).into(), extra)
    }

    /// A credit note against an authorized invoice: all of it unless other lines are given.
    pub fn draft_credit_note(
        &self,
        invoice_number: &str,
        reason: &str,
        lines: Vec<Line>,
        extra: Extra,
    ) -> Result<Previewed> {
        let invoice = self.invoice(invoice_number)?;
        let total = invoice.total();
        let lines = if lines.is_empty() { invoice.lines } else { lines };
        let mut voucher = self.priced(VoucherKind::CreditNote, invoice.buyer, lines);
        if voucher.total() > total {
            return Err(refused(format!(
                "The credit note ({}) exceeds the invoice ({total})",
                voucher.total()
            )));
        }
        voucher.modified = Some(modified(&invoice.numbered, reason));
        self.draft(voucher.into(), extra)
    }

    pub fn draft_debit_note(
        &self,
        invoice_number: &str,
        charges: Vec<Line>,
        form: PaymentForm,
        extra: Extra,
    ) -> Result<Previewed> {
        let invoice = self.invoice(invoice_number)?;
        let mut voucher = self.priced(VoucherKind::DebitNote, invoice.buyer, charges);
        voucher.modified = Some(modified(&invoice.numbered, ""));
        self.draft(paid(voucher, form).into(), extra)
    }

    pub fn draft_remission_guide(
        &self,
        journey: Journey,
        recipients: Vec<Recipient>,
        extra: Extra,
    ) -> Result<Previewed> {
        let Journey { carrier, plate, departure, starts_on, ends_on } = journey;
        if ends_on < starts_on {
            return Err(refused(format!(
                "The transport ends on {ends_on}, before it starts on {starts_on}"
            )));
        }
        let guide = RemissionGuide {
            numbered: self.blank(VoucherKind::RemissionGuide),
            carrier: self.book.client(&carrier)?,
            plate,
            departure,
            starts_on,
            ends_on,
            recipients,
            extra: Vec::new(),
        };
        self.draft(guide.into(), extra)
    }

    pub fn draft_withholding(
        &self,
        subject: &str,
        fiscal_period: Date,
        documents: Vec<SupportDocument>,
        related_party: bool,
        subject_type: Option<SubjectType>,
        extra: Extra,
    ) -> Result<Previewed> {
        let held = Withholding {
            numbered: self.blank(VoucherKind::Withholding),
            subject: self.book.client(subject)?,
            fiscal_period: fiscal_period.first_of_month(),
            documents,
            related_party,
            subject_type,
            extra: Vec::new(),
        };
        self.draft(held.into(), extra)
    }

    pub fn drafts(&self) -> Result<Vec<Previewed>> {
        let profile = self.book.profile()?;
        let now = self.now();
        let waiting = self.book.drafts()?.into_iter();
        waiting
            .map(|draft| {
                let voucher = self.upcoming(&draft, &profile, now)?;
                let preview = self.book.preview(&draft.identifier)?;
                Ok(Previewed { draft, voucher, preview })
            })
            .collect()
    }

    pub fn discard(&self, identifier: &str) -> Result<Vec<Previewed>> {
        self.book.discard_draft(identifier)?;
        self.drafts()
    }

    /// The voucher signed and kept under its number, which a failed signature gives back.
    fn sealed(
        &self,
        voucher: &AnyVoucher,
        issuer: &Issuer,
        credential: &Credential,
        now: Timestamp,
    ) -> Result<Vec<u8>> {
        match sign_voucher(voucher, issuer, credential, now) {
            Ok(document) => {
                self.book.keep_signed(voucher, &document)?;
                Ok(document)
            }
            Err(broken) => {
                self.book.release(voucher)?;
                Err(broken.into())
            }
        }
    }

    /// The draft goes once its voucher is filed; one the SRI never took stays a draft.
    pub fn issue(&self, identifier: &str) -> Result<Filed> {
        let draft = self.book.draft(identifier)?;
        let profile = self.book.profile()?;
        let credential = (self.signature)()?;
        let now = self.now();
        let sequential = self.book.reserve(profile.series(draft.voucher.kind()))?;
        let voucher = self.numbered(&draft, &profile, sequential, now)?;
        let document = self.sealed(&voucher, &profile.issuer, &credential, now)?;
        let delivered = self.deliver(voucher, &document);
        if matches!(&delivered, Ok(_) | Err(Broken::Library(Error::SriUnavailable(_)))) {
            self.book.discard_draft(identifier)?;
        }
        delivered.map_err(|broken| kept(broken, identifier))
    }

    fn filed(&self, voucher: &AnyVoucher) -> Result<Filed> {
        let held = voucher.numbered();
        self.book.filed(held.environment, held.kind, &held.number())
    }

    /// Numbered anew from the book while the SRI holds the number under another access key.
    fn renumbered(
        &self,
        sri: &dyn Sri,
        voucher: &mut AnyVoucher,
        mut reception: Reception,
    ) -> Result<Reception> {
        let issuer = self.book.profile()?.issuer;
        let credential = (self.signature)()?;
        let mut replaced = self.book.replaced(voucher)?;
        for _ in 0..MOST_RENUMBERINGS {
            self.book.keep_taken(voucher, &reception.messages)?;
            replaced.push(voucher.number());
            let now = self.now();
            let sequential = self.book.reserve(Series::of(voucher))?;
            *voucher = sequenced(voucher.clone(), &issuer.ruc, sequential, now)?;
            let document = self.sealed(voucher, &issuer, &credential, now)?;
            self.book.keep_replaced(voucher, &replaced)?;
            reception = sri.send(&document)?;
            if !reception.number_taken() {
                return Ok(reception);
            }
        }
        self.book.keep_taken(voucher, &reception.messages)?;
        let held = voucher.numbered();
        Err(Broken::NumbersTaken(format!(
            "The SRI already had {} to {} registered under other access keys: another system \
             issues {} vouchers from {}-{}; give this issuer an emission point of its own",
            replaced[0],
            held.number(),
            held.kind,
            held.establishment,
            held.point
        )))
    }

    fn deliver(&self, mut voucher: AnyVoucher, document: &[u8]) -> Result<Filed> {
        let sri = (self.sri_for)(voucher.numbered().environment);
        let answer =
            self.answered(sri.as_ref(), &mut voucher, document).map_err(|broken| match broken {
                Broken::Library(Error::SriUnavailable(reason)) => {
                    let number = voucher.number();
                    Error::SriUnavailable(format!(
                        "{number} is filed as pending; check it again later: {reason}"
                    ))
                    .into()
                }
                other => other,
            })?;
        match answer {
            Some(answer) if answer.authorized => {
                let printed = self.print(&answer.record)?;
                self.book.keep_authorized(&voucher, &answer.record, &printed)?;
            }
            Some(answer) => self.book.keep_refused(&voucher, &answer.messages)?,
            None => {}
        }
        self.filed(&voucher)
    }

    /// The SRI's answer to a document: a refusal at its door counts as one.
    fn answered(
        &self,
        sri: &dyn Sri,
        voucher: &mut AnyVoucher,
        document: &[u8],
    ) -> Result<Option<eqinvoice::Authorization>> {
        let mut reception = sri.send(document)?;
        if reception.number_taken() {
            reception = self.renumbered(sri, voucher, reception)?;
        }
        if !reception.received && !reception.already_there() {
            return Ok(Some(eqinvoice::Authorization {
                authorized: false,
                authorized_at: None,
                record: String::new(),
                messages: reception.messages,
            }));
        }
        (self.wait)(AUTHORIZATION_WAIT);
        Ok(sri.authorize(&voucher.numbered().access_key)?)
    }

    pub fn vouchers(&self) -> Result<Vec<Filed>> {
        self.book.vouchers(self.book.profile()?.environment)
    }

    pub fn sales(&self, since: Date, until: Date) -> Result<SalesReport> {
        let (mut authorized, mut pending) = (Vec::new(), Vec::new());
        for filed in self.vouchers()? {
            match filed.standing {
                Standing::Authorized => authorized.push(filed.voucher),
                Standing::Pending => pending.push(filed.voucher),
                Standing::Refused => {}
            }
        }
        let pending = issued_between(pending, since, until)?;
        Ok(SalesReport {
            sales: period_sales(&authorized, since, until)?,
            pending: pending
                .iter()
                .map(|held| PendingVoucher { kind: held.kind(), number: held.number() })
                .collect(),
        })
    }

    /// A pending voucher sent again and asked for; any other comes back as it stands.
    pub fn check(&self, number: &str, kind: VoucherKind) -> Result<Filed> {
        let filed = self.book.filed(self.book.profile()?.environment, kind, number)?;
        if filed.standing != Standing::Pending {
            return Ok(filed);
        }
        let document = self.book.signed_document(&filed.voucher)?;
        match self.deliver(filed.voucher.clone(), &document) {
            Err(taken @ Broken::NumbersTaken(_)) => {
                let mut voucher = filed.voucher;
                let issued_on = voucher.numbered().issued_on;
                *voucher.numbered_mut() = unnumbered(kind, issued_on);
                Err(kept(taken, &self.hold(voucher)?.draft.identifier))
            }
            delivered => delivered,
        }
    }
}

fn modified(invoice: &Numbered, reason: &str) -> Modified {
    Modified { number: invoice.number(), issued_on: invoice.issued_on, reason: reason.to_owned() }
}

impl Profile {
    fn series(&self, kind: VoucherKind) -> Series<'_> {
        Series {
            environment: self.environment,
            kind,
            establishment: &self.establishment,
            point: &self.point,
        }
    }
}
