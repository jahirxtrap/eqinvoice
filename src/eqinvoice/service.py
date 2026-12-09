from __future__ import annotations

import base64
import ssl
from collections.abc import Callable, Sequence
from copy import deepcopy
from dataclasses import dataclass
from datetime import UTC, datetime
from typing import Protocol

import httpx
from lxml import etree

from eqinvoice.errors import SriUnavailable, VoucherInvalid
from eqinvoice.model import Environment
from eqinvoice.protocol import (
    ALREADY_REGISTERED,
    AUTHORIZATION_NS,
    AUTHORIZATION_PATH,
    AUTHORIZED,
    BATCH_ROOT,
    BATCH_VERSION,
    CLOCK,
    ENVIRONMENT_CODES,
    ENVIRONMENT_NAMES,
    HOSTS,
    MESSAGE_ERROR,
    MOST_BATCH_BYTES,
    MOST_BATCH_VOUCHERS,
    NOT_AUTHORIZED,
    PARSER,
    RECEIVED,
    RECEPTION_NS,
    RECEPTION_PATH,
    RETURNED,
    SEQUENTIAL_REGISTERED,
    SEQUENTIAL_REGISTERED_TEXT,
    SOAP_NS,
    STILL_PROCESSING,
    USER_AGENT,
)
from eqinvoice.protocol import text_at as _text

TIMEOUT_SECONDS = 30.0
SERVER_FAILURE = 500
SOAP_HEADERS = {
    "Content-Type": "text/xml; charset=utf-8",
    "SOAPAction": '""',
    "User-Agent": USER_AGENT,
}
NUMBERING_TAGS = tuple(
    f"infoTributaria/{tag}"
    for tag in ("ambiente", "ruc", "codDoc", "estab", "ptoEmi", "secuencial")
)


@dataclass(frozen=True)
class Message:
    identifier: str
    text: str
    detail: str
    kind: str


@dataclass(frozen=True)
class Reception:
    received: bool
    messages: tuple[Message, ...]

    @property
    def already_there(self) -> bool:
        """Sent before, so its answer waits at the authorization service."""
        return any(
            message.identifier in (ALREADY_REGISTERED, STILL_PROCESSING)
            for message in self.messages
        )

    @property
    def number_taken(self) -> bool:
        """Returned because its number went out under another access key; nothing was kept."""
        return any(message.identifier == SEQUENTIAL_REGISTERED for message in self.messages)


@dataclass(frozen=True)
class Authorization:
    authorized: bool
    authorized_at: datetime | None
    record: str
    messages: tuple[Message, ...]


class Sri(Protocol):
    def send(self, document: bytes) -> Reception: ...

    def authorize(self, access_key: str) -> Authorization | None: ...


class BatchSri(Sri, Protocol):
    def authorize_batch(self, access_key: str) -> dict[str, Authorization]: ...


def batch(documents: Sequence[bytes], ruc: str, access_key: str) -> bytes:
    """Signed vouchers in one lote under its own access key, sent with Sri.send like a voucher."""
    if not 0 < len(documents) <= MOST_BATCH_VOUCHERS:
        raise VoucherInvalid(f"A lote carries from 1 to {MOST_BATCH_VOUCHERS} vouchers")
    lote = etree.Element(BATCH_ROOT, version=BATCH_VERSION)
    etree.SubElement(lote, "claveAcceso").text = access_key
    etree.SubElement(lote, "ruc").text = ruc
    held = etree.SubElement(lote, "comprobantes")
    for document in documents:
        etree.SubElement(held, "comprobante").text = etree.CDATA(document.decode())
    written = etree.tostring(lote, xml_declaration=True, encoding="UTF-8")
    if len(written) > MOST_BATCH_BYTES:
        raise VoucherInvalid(f"A lote weighs at most {MOST_BATCH_BYTES} bytes, not {len(written)}")
    return written


def _messages(element: etree._Element | None) -> tuple[Message, ...]:
    if element is None:
        return ()
    return tuple(
        Message(
            identifier=_text(message, "identificador"),
            text=_text(message, "mensaje"),
            detail=_text(message, "informacionAdicional"),
            kind=_text(message, "tipo"),
        )
        for message in element.iterfind(".//mensaje")
    )


def _envelope(namespace: str, operation: str, argument: str, value: str) -> bytes:
    envelope = etree.Element(f"{{{SOAP_NS}}}Envelope", nsmap={"soapenv": SOAP_NS, "ec": namespace})
    etree.SubElement(envelope, f"{{{SOAP_NS}}}Header")
    call = etree.SubElement(
        etree.SubElement(envelope, f"{{{SOAP_NS}}}Body"), f"{{{namespace}}}{operation}"
    )
    etree.SubElement(call, argument).text = value
    return etree.tostring(envelope, xml_declaration=True, encoding="UTF-8")


def _serialized(record: etree._Element) -> str:
    return etree.tostring(record, xml_declaration=True, encoding="UTF-8").decode()


def _stamp(written: str) -> datetime | None:
    try:
        return datetime.fromisoformat(written)
    except ValueError:
        return None


def _kept(answered: etree._Element) -> etree._Element:
    """The SRI's record as it answered it, with the voucher inside kept as character data."""
    record = etree.Element("autorizacion")
    for child in answered:
        if child.tag == "comprobante":
            etree.SubElement(record, "comprobante").text = etree.CDATA(child.text or "")
        else:
            record.append(deepcopy(child))
    return record


class SriWebServices:
    def __init__(
        self,
        environment: Environment,
        timeout: float = TIMEOUT_SECONDS,
        verify: ssl.SSLContext | bool = True,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        self.environment = environment
        self._client = httpx.Client(
            base_url=HOSTS[environment], timeout=timeout, verify=verify, transport=transport
        )

    def _post(self, path: str, body: bytes) -> etree._Element:
        try:
            response = self._client.post(path, content=body, headers=SOAP_HEADERS)
        except httpx.HTTPError as unreachable:
            raise SriUnavailable(str(unreachable)) from unreachable
        if response.status_code >= SERVER_FAILURE:
            raise SriUnavailable(f"{response.status_code} from the SRI")
        try:
            return etree.fromstring(response.content, PARSER)
        except etree.XMLSyntaxError as unreadable:
            raise SriUnavailable(
                f"the SRI answered something that is not XML: {unreadable}"
            ) from None

    def send(self, document: bytes) -> Reception:
        payload = base64.b64encode(document).decode()
        answer = self._post(
            RECEPTION_PATH, _envelope(RECEPTION_NS, "validarComprobante", "xml", payload)
        )
        state = _text(answer, ".//RespuestaRecepcionComprobante/estado")
        if state not in (RECEIVED, RETURNED):
            raise SriUnavailable(f"the reception service answered without a state: {state!r}")
        return Reception(
            received=state == RECEIVED,
            messages=_messages(answer.find(".//RespuestaRecepcionComprobante/comprobantes")),
        )

    def authorize(self, access_key: str) -> Authorization | None:
        """How the voucher stands at the authorization service; None while still processing."""
        answer = self._post(
            AUTHORIZATION_PATH,
            _envelope(
                AUTHORIZATION_NS, "autorizacionComprobante", "claveAccesoComprobante", access_key
            ),
        )
        return _standing(
            answer.findall(".//RespuestaAutorizacionComprobante/autorizaciones/autorizacion")
        )

    def authorize_batch(self, access_key: str) -> dict[str, Authorization]:
        """How each voucher of a lote stands, by its own access key; none while still processing."""
        answer = self._post(
            AUTHORIZATION_PATH,
            _envelope(
                AUTHORIZATION_NS, "autorizacionComprobanteLote", "claveAccesoLote", access_key
            ),
        )
        records: dict[str, list[etree._Element]] = {}
        for record in answer.iterfind(".//RespuestaAutorizacionLote/autorizaciones/autorizacion"):
            records.setdefault(_voucher_key(record), []).append(record)
        return {
            key: standing
            for key, held in records.items()
            if (standing := _standing(held)) is not None
        }


def _voucher_key(record: etree._Element) -> str:
    inner = _text(record, "comprobante")
    held = etree.fromstring(inner.encode(), PARSER) if inner else None
    return _text(held, "infoTributaria/claveAcceso") or _text(record, "numeroAutorizacion")


def _standing(records: list[etree._Element]) -> Authorization | None:
    if not records:
        return None
    chosen = next(
        (record for record in records if _text(record, "estado") == AUTHORIZED), records[-1]
    )
    state = _text(chosen, "estado")
    if state not in (AUTHORIZED, NOT_AUTHORIZED):
        return None
    return Authorization(
        authorized=state == AUTHORIZED,
        authorized_at=_stamp(_text(chosen, "fechaAutorizacion")),
        record=_serialized(_kept(chosen)),
        messages=_messages(chosen.find("mensajes")),
    )


def _now() -> datetime:
    return datetime.now(UTC)


class SimulatedSri:
    """An SRI on the spot: it authorizes what it receives and returns a number sent twice."""

    def __init__(self, clock: Callable[[], datetime] = _now) -> None:
        self._clock = clock
        self._received: dict[str, bytes] = {}
        self._numbers: dict[tuple[str, ...], str] = {}
        self._batches: dict[str, tuple[str, ...]] = {}

    def send(self, document: bytes) -> Reception:
        held = etree.fromstring(document, PARSER)
        if held.tag != BATCH_ROOT:
            key = _text(held, "infoTributaria/claveAcceso")
            number = tuple(_text(held, tag) for tag in NUMBERING_TAGS)
            if self._numbers.setdefault(number, key) != key:
                taken = Message(
                    SEQUENTIAL_REGISTERED, SEQUENTIAL_REGISTERED_TEXT, "", MESSAGE_ERROR
                )
                return Reception(received=False, messages=(taken,))
            self._received[key] = document
            return Reception(received=True, messages=())
        inside = [(item.text or "").encode() for item in held.iterfind("comprobantes/comprobante")]
        for voucher in inside:
            self.send(voucher)
        self._batches[_text(held, "claveAcceso")] = tuple(
            _text(etree.fromstring(voucher, PARSER), "infoTributaria/claveAcceso")
            for voucher in inside
        )
        return Reception(received=True, messages=())

    def authorize_batch(self, access_key: str) -> dict[str, Authorization]:
        return {
            key: standing
            for key in self._batches.get(access_key, ())
            if (standing := self.authorize(key)) is not None
        }

    def authorize(self, access_key: str) -> Authorization | None:
        document = self._received.get(access_key)
        if document is None:
            return None
        voucher = etree.fromstring(document, PARSER)
        codes = {code: environment for environment, code in ENVIRONMENT_CODES.items()}
        environment = codes[_text(voucher, "infoTributaria/ambiente")]
        now = self._clock()
        record = etree.Element("autorizacion")
        etree.SubElement(record, "estado").text = AUTHORIZED
        etree.SubElement(record, "numeroAutorizacion").text = access_key
        etree.SubElement(record, "fechaAutorizacion").text = now.astimezone(CLOCK).isoformat(
            timespec="seconds"
        )
        etree.SubElement(record, "ambiente").text = ENVIRONMENT_NAMES[environment]
        etree.SubElement(record, "comprobante").text = etree.CDATA(document.decode())
        etree.SubElement(record, "mensajes")
        return Authorization(
            authorized=True, authorized_at=now, record=_serialized(record), messages=()
        )
