from collections.abc import Sequence
from dataclasses import dataclass
from datetime import datetime
from enum import StrEnum
from pathlib import Path
from typing import final

from eqinvoice import Credential

class Authority(StrEnum):
    TRUSTED = "trusted"
    UNKNOWN = "unknown"
    SELF_SIGNED = "self_signed"

class IdentificationKind(StrEnum):
    PASSPORT = "passport"
    IDENTITY_CARD = "identity_card"
    PERSONAL_NUMBER = "personal_number"
    TAX_NUMBER = "tax_number"
    ELECTRONIC_IDENTITY = "electronic_identity"
    VAT_NUMBER = "vat_number"
    TRADE_REGISTER = "trade_register"
    PAYMENT_PROVIDER = "payment_provider"
    LEGAL_ENTITY = "legal_entity"
    ECONOMIC_OPERATOR = "economic_operator"
    EXCISE_NUMBER = "excise_number"
    LOCAL_SCHEME = "local_scheme"

class Integrity(StrEnum):
    INTACT = "intact"
    ALTERED = "altered"
    UNSUPPORTED = "unsupported"

class LaterChange(StrEnum):
    SIGNATURES = "signatures"
    FORM_FIELDS = "form_fields"
    ANNOTATIONS = "annotations"
    TAGS = "tags"
    CONTENT = "content"

@dataclass(frozen=True)
class Identification:
    """A document or number a certificate identifies its signer by, or their company."""

    kind: IdentificationKind
    country: str | None
    number: str

@dataclass(frozen=True)
class PdfPreview:
    """How a document will look once signed, to be approved: a PDF nobody has signed yet."""

    document: bytes
    signer: Signer
    placement: Placement | None
    pages: int
    field: str
    open_fields: tuple[str, ...]
    signatures: int

@dataclass(frozen=True)
class PdfSignature:
    """One signature of a PDF: whose, when, and whether the document is what they signed."""

    field: str
    integrity: Integrity
    detail: str | None
    signer: Signer | None
    authority: Authority
    in_force: bool
    signed_at: datetime | None
    timestamp: Timestamped | None
    reason: str | None
    location: str | None
    algorithm: str | None
    covers_document: bool
    later_changes: tuple[LaterChange, ...]

@dataclass(frozen=True)
class Placement:
    """Where a stamp goes, in millimetres from its page's top left corner as it is seen."""

    page: int
    x_mm: float
    y_mm: float
    width_mm: float
    height_mm: float

@dataclass(frozen=True)
class SignatureRequest:
    """How a PDF is to be signed; as it is, the stamp goes at the end of the last page."""

    visible: bool = ...
    page: int | None = ...
    x_mm: float | None = ...
    y_mm: float | None = ...
    width_mm: float | None = ...
    qr: bool = ...
    language: str = ...
    words: StampWords | None = ...
    reason: str | None = ...
    location: str | None = ...
    field: str | None = ...
    font: Path | None = ...

@dataclass(frozen=True)
class Signer:
    """Whose a certificate is, from any authority of any country."""

    name: str
    identifications: tuple[Identification, ...]
    subject_serial: str | None
    organization: str | None
    issuer: str
    serial: str
    valid_from: datetime
    valid_until: datetime

@dataclass(frozen=True)
class StampWords:
    """The words a stamp is written with."""

    signed_by: str
    issuer: str
    reason: str
    location: str
    preview: str

@final
class TimestampAuthority:
    """A timestamping authority (RFC 3161); its address carries its user and password if any."""
    def __new__(cls, address: str, timeout: float = ...) -> TimestampAuthority: ...

@dataclass(frozen=True)
class Timestamped:
    """When an authority of timestamps says a signature already existed."""

    at: datetime
    signer: Signer
    authority: Authority

def is_preview(document: bytes) -> bool:
    """Whether a PDF is a preview of one to sign."""

def preview(
    document: bytes,
    request: SignatureRequest,
    credential: Credential,
    at: datetime,
    password: str | None = ...,
) -> PdfPreview:
    """How a PDF will look once signed, and where the stamp goes; it signs nothing."""

def sign(
    document: bytes,
    request: SignatureRequest,
    credential: Credential,
    at: datetime,
    password: str | None = ...,
    timestamps: TimestampAuthority | None = ...,
) -> bytes:
    """A PDF signed with a PAdES signature, its own bytes and earlier signatures untouched."""

def sign_preview(
    preview: bytes,
    credential: Credential,
    at: datetime,
    password: str | None = ...,
    timestamps: TimestampAuthority | None = ...,
) -> bytes:
    """The original of a preview signed as the preview shows, once it proves to be that preview."""

def stamp_languages() -> list[str]:
    """The languages a stamp's words come in, by their ISO 639-1 codes."""

def stamp_words(language: str) -> StampWords:
    """A stamp's words in a language, whatever region its code adds."""

def verify(
    document: bytes, password: str | None = ..., trusted: Sequence[bytes] = ...
) -> tuple[PdfSignature, ...]:
    """Every signature of a PDF, judged without asking anyone; trusted holds certificates."""
