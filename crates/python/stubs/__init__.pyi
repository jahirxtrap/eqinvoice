from collections.abc import Callable, Iterable, Sequence
from dataclasses import dataclass
from datetime import date, datetime
from decimal import Decimal
from enum import StrEnum
from os import PathLike
from typing import Protocol, Self, TypeVar, final

_Dated = TypeVar("_Dated", bound=Numbered)

@dataclass(frozen=True)
class Abroad:
    """A payment abroad, by the ATS catalog's regime and country codes."""

    regime: str
    country: str
    double_taxation: bool
    withheld_by_law: bool
    preferential: bool

@dataclass(frozen=True)
class Authorization:
    """How the SRI authorized a voucher or why it did not, with its record as it answered it."""

    authorized: bool
    authorized_at: datetime | None
    record: str
    messages: tuple[Message, ...]

class BatchSri(Sri, Protocol):
    """An Sri that also answers authorize_batch(access_key)."""

    def authorize_batch(self, access_key: str) -> dict[str, Authorization]: ...

@dataclass(frozen=True)
class Buyer:
    """The other party: the buyer, a settlement's supplier, a guide's carrier or the withheld."""

    kind: BuyerKind
    identification: str | None = ...
    name: str | None = ...
    email: str | None = ...
    address: str | None = ...

class BuyerKind(StrEnum):
    RUC = "ruc"
    CEDULA = "cedula"
    PASSPORT = "passport"
    FINAL_CONSUMER = "final_consumer"
    FOREIGN = "foreign"

@final
class Credential:
    """A signature that can sign: its key and the certificate that says whose it is."""
    @property
    def certificate(self) -> bytes: ...

class CredentialProblem(StrEnum):
    MISSING = "missing"
    UNREADABLE = "unreadable"
    OUT_OF_DATE = "out_of_date"
    NOT_FOR_SIGNING = "not_for_signing"
    NOT_THE_ISSUERS = "not_the_issuers"

class CredentialRefused(RuntimeError):
    """The signature cannot sign, and problem says why."""

    problem: CredentialProblem
    def __init__(self, problem: CredentialProblem, reason: str) -> None: ...

class Environment(StrEnum):
    TEST = "test"
    PRODUCTION = "production"

@dataclass(frozen=True)
class Establishment:
    number: str
    address: str
    trade_name: str | None
    head_office: bool
    open: bool

@dataclass(frozen=True)
class GuideItem:
    description: str
    quantity: Decimal
    code: str | None = ...
    extra_code: str | None = ...
    details: tuple[tuple[str, str], ...] = ...

@dataclass(frozen=True)
class Issued:
    """A voucher as the SRI authorized it."""

    voucher: AnyVoucher
    issuer: Issuer
    authorized_at: datetime
    authorization_number: str
    total: Decimal
    ice: Decimal = ...
    irbpnr: Decimal = ...
    tip: Decimal | None = ...

@dataclass(frozen=True)
class Issuer:
    legal_name: str
    ruc: str
    head_office_address: str
    keeps_accounts: bool
    trade_name: str | None = ...
    special_taxpayer: str | None = ...
    withholding_agent: str | None = ...
    rimpe: bool = ...
    system_provider_ruc: str | None = ...
    popular_business: bool = ...

@dataclass(frozen=True)
class Line:
    """One line, already split: every amount before IVA, then the IVA itself."""

    code: str
    description: str
    quantity: Decimal
    unit_price: Decimal
    discount: Decimal
    subtotal: Decimal
    vat: Decimal
    rate_code: str
    rate_percentage: Decimal

@dataclass(frozen=True)
class Message:
    identifier: str
    text: str
    detail: str
    kind: str

@dataclass(frozen=True)
class Modified:
    number: str
    issued_on: date
    reason: str

@dataclass(frozen=True)
class Numbered:
    kind: VoucherKind
    environment: Environment
    access_key: str
    establishment: str
    point: str
    sequential: int
    establishment_address: str
    issued_on: date
    @property
    def number(self) -> str: ...

@dataclass(frozen=True)
class Payment:
    """Part of what an invoice was paid with: the SRI's payment form and the amount."""

    form: PaymentForm
    amount: Decimal

class PaymentForm(StrEnum):
    WITHOUT_FINANCIAL_SYSTEM = "01"
    DEBT_COMPENSATION = "15"
    DEBIT_CARD = "16"
    ELECTRONIC_MONEY = "17"
    PREPAID_CARD = "18"
    CREDIT_CARD = "19"
    WITH_FINANCIAL_SYSTEM = "20"
    ENDORSED_SECURITIES = "21"

class PdfRefused(ValueError):
    """The PDF cannot be read, or cannot be signed as asked."""

@dataclass(frozen=True)
class PeriodSales:
    since: date
    until: date
    invoices: int
    credit_notes: int
    rates: tuple[RateSales, ...]
    vat: Decimal
    debit_notes: int = ...

@dataclass(frozen=True)
class RateSales:
    code: str
    rate: Decimal
    gross: Decimal
    net: Decimal
    vat: Decimal

@dataclass(frozen=True)
class Reception:
    """What the reception service answered to a signed document."""

    received: bool
    messages: tuple[Message, ...]
    @property
    def already_there(self) -> bool: ...
    @property
    def number_taken(self) -> bool: ...

@dataclass(frozen=True)
class Recipient:
    identification: str
    name: str
    address: str
    reason: str
    items: tuple[GuideItem, ...]
    route: str | None = ...
    destination: str | None = ...
    customs_document: str | None = ...
    supporting: Reference | None = ...

@dataclass(frozen=True)
class Reference:
    """A document named by its SRI type code, such as 01 for an invoice, and its number."""

    document_code: str
    number: str
    issued_on: date
    authorization: str | None = ...

class Registry(Protocol):
    """Where a RUC is looked up: find(ruc), None if nobody holds it."""

    def find(self, ruc: str) -> Taxpayer | None: ...

@dataclass(frozen=True)
class RemissionGuide(Numbered):
    carrier: Buyer
    plate: str
    departure: str
    starts_on: date
    ends_on: date
    recipients: tuple[Recipient, ...]
    extra: tuple[tuple[str, str], ...] = ...
    @property
    def party(self) -> Buyer: ...

@dataclass(frozen=True)
class Retention:
    tax: RetentionTax
    code: str
    base: Decimal
    percentage: Decimal
    withheld: Decimal

class RetentionTax(StrEnum):
    INCOME = "1"
    VAT = "2"
    ISD = "6"

@dataclass(frozen=True)
class SignatureDetails:
    subject: str
    issuer: str
    serial: str
    valid_from: datetime
    valid_until: datetime
    rucs: tuple[str, ...] = ...

@final
class SimulatedRegistry:
    """A registry that holds the taxpayers it is given."""
    def __new__(cls, *taxpayers: Taxpayer) -> Self: ...
    def find(self, ruc: str) -> Taxpayer | None: ...

@final
class SimulatedSri:
    """An SRI on the spot: it authorizes what it receives and returns a number sent twice."""

    def __new__(cls, clock: Callable[[], datetime] | None = ...) -> Self: ...
    def authorize(self, access_key: str) -> Authorization | None: ...
    def authorize_batch(self, access_key: str) -> dict[str, Authorization]: ...
    def send(self, document: bytes) -> Reception: ...

class Sri(Protocol):
    """The SRI's two services: send(document) and authorize(access_key)."""

    def send(self, document: bytes) -> Reception: ...
    def authorize(self, access_key: str) -> Authorization | None: ...

@final
class SriRegistry:
    """The SRI's public registry of taxpayers, or another address that answers like it."""

    def __new__(cls, timeout: float = ..., host: str | None = ...) -> Self: ...
    def find(self, ruc: str) -> Taxpayer | None: ...

class SriUnavailable(RuntimeError):
    """The SRI could not be reached or failed; the same voucher can be sent again."""

@final
class SriWebServices:
    """The SRI's web services in one environment, or at another address that answers like them."""

    def __new__(
        cls, environment: Environment, timeout: float = ..., host: str | None = ...
    ) -> Self: ...
    def authorize(self, access_key: str) -> Authorization | None: ...
    def authorize_batch(self, access_key: str) -> dict[str, Authorization]: ...
    @property
    def environment(self) -> Environment: ...
    def send(self, document: bytes) -> Reception: ...

class SubjectType(StrEnum):
    PERSON = "01"
    COMPANY = "02"

@dataclass(frozen=True)
class SupportDocument:
    """The purchase a withholding stands on; support_code is the ATS catalog's."""

    support_code: str
    document: Reference
    taxes: tuple[TaxGroup, ...]
    retentions: tuple[Retention, ...]
    payments: tuple[Payment, ...]
    registered_on: date | None = ...
    abroad: Abroad | None = ...
    @property
    def subtotal(self) -> Decimal: ...
    @property
    def total(self) -> Decimal: ...
    @property
    def withheld(self) -> Decimal: ...
    @property
    def payment_forms(self) -> tuple[Payment, ...]: ...

@dataclass(frozen=True)
class TaxGroup:
    code: str
    base: Decimal
    vat: Decimal
    rate: Decimal

@dataclass(frozen=True)
class Taxpayer:
    ruc: str
    legal_name: str
    active: bool
    regime: str
    keeps_accounts: bool
    withholding_agent: bool
    special_taxpayer: bool
    activity: str
    establishments: tuple[Establishment, ...]
    category: str = ...
    @property
    def head_office(self) -> Establishment | None: ...
    def establishment(self, number: str) -> Establishment | None: ...
    def issuer(
        self,
        trade_name: str | None = ...,
        withholding_agent: str | None = ...,
        special_taxpayer: str | None = ...,
        system_provider_ruc: str | None = ...,
    ) -> Issuer: ...

class TimestampUnavailable(RuntimeError):
    """The timestamping authority gave no timestamp; it can be asked again."""

@dataclass(frozen=True)
class Voucher(Numbered):
    """The priced kinds; a debit note's lines are its charges."""

    buyer: Buyer
    lines: tuple[Line, ...]
    payments: tuple[Payment, ...] = ...
    modified: Modified | None = ...
    extra: tuple[tuple[str, str], ...] = ...
    @property
    def subtotal(self) -> Decimal: ...
    @property
    def discount(self) -> Decimal: ...
    @property
    def vat(self) -> Decimal: ...
    @property
    def total(self) -> Decimal: ...
    @property
    def tax_groups(self) -> tuple[TaxGroup, ...]: ...
    @property
    def payment_forms(self) -> tuple[Payment, ...]: ...
    @property
    def party(self) -> Buyer: ...

class VoucherInvalid(ValueError):
    """The voucher does not satisfy the SRI's rules, or the document holds none."""

class VoucherKind(StrEnum):
    INVOICE = "invoice"
    CREDIT_NOTE = "credit_note"
    DEBIT_NOTE = "debit_note"
    PURCHASE_SETTLEMENT = "purchase_settlement"
    REMISSION_GUIDE = "remission_guide"
    WITHHOLDING = "withholding"

@dataclass(frozen=True)
class Withholding(Numbered):
    subject: Buyer
    fiscal_period: date
    documents: tuple[SupportDocument, ...]
    related_party: bool = ...
    subject_type: SubjectType | None = ...
    extra: tuple[tuple[str, str], ...] = ...
    @property
    def withheld(self) -> Decimal: ...
    @property
    def party(self) -> Buyer: ...

AnyVoucher = Voucher | RemissionGuide | Withholding

def access_key(
    issued_on: date,
    kind: VoucherKind,
    ruc: str,
    environment: Environment,
    establishment: str,
    point: str,
    sequential: int,
) -> str:
    """The clave de acceso, with a fresh numeric code and its check digit."""

def batch(documents: Sequence[bytes], ruc: str, access_key: str) -> bytes:
    """Signed vouchers in one lote under its own access key, sent like a voucher."""

def build(voucher: AnyVoucher, issuer: Issuer) -> bytes:
    """The voucher as the SRI's unsigned XML."""

def cents(amount: Decimal) -> Decimal:
    """The amount to the cent, halves rounded away from zero."""

def check_digit(digits: str) -> str:
    """The SRI's modulo 11 digit over a run of digits."""

def details(credential: Credential) -> SignatureDetails:
    """The signature as a person reads it, whether or not it is still valid."""

def issue_date(now: datetime) -> date:
    """The day it is on the SRI's clock."""

def issued_between(vouchers: Iterable[_Dated], since: date, until: date) -> tuple[_Dated, ...]:
    """The vouchers issued from one day to the other, both included."""

def issued_to(credential: Credential, ruc: str) -> Credential:
    """Refused if it signs no vouchers or names other RUCs; naming none, the SRI judges it."""

def issuer_legend(issuer: Issuer) -> str | None:
    """The regime's legend an issuer carries, if any."""

def load_credential(data: bytes, password: str) -> Credential:
    """The .p12's keys whose certificates sign, past any key that only enciphers."""

def period_sales(vouchers: Iterable[Numbered], since: date, until: date) -> PeriodSales:
    """Invoices and debit notes add up, credit notes offset them; other kinds are no sales."""

def price_line(
    code: str,
    description: str,
    quantity: Decimal,
    unit_price: Decimal,
    rate_code: str,
    discount: Decimal = ...,
) -> Line:
    """A line with its subtotal and its IVA worked out to the cent."""

def read(record: str) -> Issued:
    """The voucher an authorization record holds, as the SRI authorized it."""

def read_credential(path: str | PathLike[str], password: str) -> Credential:
    """The signature a .p12 file holds."""

def read_voucher(document: bytes) -> AnyVoucher:
    """The voucher a signed or unsigned document carries."""

def rimpe_legend() -> str:
    """The legend the SRI asks a RIMPE taxpayer to carry."""

def sign(document: bytes, credential: Credential, at: datetime) -> bytes:
    """An unsigned document signed as the SRI asks, its root being the element named comprobante."""

def sign_voucher(
    voucher: AnyVoucher, issuer: Issuer, credential: Credential, now: datetime
) -> bytes:
    """The voucher built, signed and checked against the SRI's schema, ready to send."""

def simulated_credential(subject: str = ...) -> Credential:
    """A self-signed signature for development and tests; the SRI itself would refuse it."""

def tax_on(base: Decimal, rate_code: str) -> TaxGroup:
    """A base with the IVA of its rate, to the cent."""

def usable(credential: Credential, now: datetime) -> Credential:
    """The signature, refused outside the days its certificate is valid."""

def validate(kind: VoucherKind, document: bytes) -> None:
    """The document checked against the SRI's schema, refused with every reason it gives."""

def voucher_number(establishment: str, point: str, sequential: int) -> str:
    """A voucher's number as the SRI prints it, such as 001-002-000000015."""

def withhold(
    tax: RetentionTax, code: str, base: Decimal, percentage: Decimal | None = ...
) -> Retention:
    """An IVA retention takes its percentage from the SRI's code; income and ISD bring theirs."""
