from __future__ import annotations

from collections.abc import Iterator
from dataclasses import asdict, replace
from datetime import UTC, datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
from io import BytesIO
from pathlib import Path
from threading import Thread

import pytest
from asn1crypto import keys, tsp, x509
from cryptography import x509 as certificates
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID
from eqinvoice import PdfRefused, TimestampUnavailable, read_credential, simulated_credential
from eqinvoice.pdf import (
    Authority,
    Identification,
    IdentificationKind,
    Integrity,
    LaterChange,
    SignatureRequest,
    TimestampAuthority,
    is_preview,
    preview,
    sign,
    sign_preview,
    stamp_languages,
    stamp_words,
    verify,
)
from pyhanko.keys import load_cert_from_pemder
from pyhanko.pdf_utils.reader import PdfFileReader
from pyhanko.sign.timestamps import DummyTimeStamper
from pyhanko.sign.validation import validate_pdf_signature
from pyhanko.sign.validation.status import PdfSignatureStatus, SignatureCoverageLevel
from pyhanko_certvalidator import ValidationContext

FIXTURES = Path(__file__).resolve().parent.parent / "crates/eqinvoice/tests/fixtures"
AGREEMENT = (FIXTURES / "pdf" / "agreement.pdf").read_bytes()
FORM = (FIXTURES / "pdf" / "form.pdf").read_bytes()
LOCKED = (FIXTURES / "pdf" / "locked.pdf").read_bytes()
ROOT = FIXTURES / "pdf" / "root.pem"
NOW = datetime.now(UTC).astimezone(timezone(timedelta(hours=-5)))
MARIA = read_credential(FIXTURES / "pdf" / "p256.p12", "fixture-password")
PERSON = read_credential(FIXTURES / "two-keys.p12", "fixture-password")
ASKED = SignatureRequest(language="es", reason="Conforme", location="Quito")


def judged(document: bytes, password: str | None = None) -> list[PdfSignatureStatus]:
    reader = PdfFileReader(BytesIO(document))
    if password:
        reader.decrypt(password.encode())
    root = load_cert_from_pemder(ROOT)
    return [
        validate_pdf_signature(held, ValidationContext(trust_roots=[root], allow_fetching=False))
        for held in reader.embedded_signatures
    ]


@pytest.mark.parametrize("key", ["p256", "p384", "p521"])
def test_another_validator_finds_every_signature_whole_and_trusted(key):
    credential = read_credential(FIXTURES / "pdf" / f"{key}.p12", "fixture-password")
    [status] = judged(sign(AGREEMENT, ASKED, credential, NOW))
    assert status.intact and status.valid and status.trusted
    assert status.coverage is SignatureCoverageLevel.ENTIRE_FILE


@pytest.mark.parametrize("document", [AGREEMENT, FORM])
def test_another_validator_finds_the_first_signature_whole_after_the_second(document):
    first = sign(document, ASKED, MARIA, NOW)
    both = judged(sign(first, ASKED, PERSON, NOW))
    assert [held.intact and held.valid for held in both] == [True, True]
    assert both[0].coverage is SignatureCoverageLevel.ENTIRE_REVISION and both[0].docmdp_ok


def test_a_locked_document_stays_locked_and_whole():
    shown = preview(LOCKED, ASKED, MARIA, NOW, "owner")
    signed = sign_preview(shown.document, MARIA, NOW, "owner")
    [status] = judged(signed, "user")
    assert status.intact and status.valid
    with pytest.raises(PdfRefused, match="password"):
        verify(signed)


def test_a_preview_carries_what_to_show_and_signs_as_it_is():
    shown = preview(AGREEMENT, ASKED, MARIA, NOW)
    assert is_preview(shown.document) and verify(shown.document) == ()
    assert shown.placement is not None and shown.placement.page == shown.pages == 2
    signed = sign_preview(shown.document, MARIA, NOW)
    [own] = verify(signed, trusted=[ROOT.read_bytes()])
    assert own.integrity is Integrity.INTACT and own.authority is Authority.TRUSTED
    assert own.signer == shown.signer and own.signed_at == NOW.replace(microsecond=0)
    passport = Identification(IdentificationKind.PASSPORT, "ZZ", "00000001")
    assert (own.signer.identifications, own.signer.subject_serial) == ((passport,), None)
    assert (own.reason, own.location, own.later_changes) == ("Conforme", "Quito", ())
    [first, _] = verify(sign(signed, ASKED, PERSON, NOW))
    assert first.later_changes == (LaterChange.SIGNATURES,)


def test_a_stamp_speaks_the_language_or_the_words_it_is_given():
    assert "es" in stamp_languages() and stamp_words("es-EC").reason == "Motivo:"
    own = replace(stamp_words("en"), signed_by="Signed on behalf of ACME by")
    request = SignatureRequest(words=own, page=1, x_mm=20, y_mm=30, width_mm=70)
    shown = preview(AGREEMENT, request, PERSON, NOW)
    assert shown.placement is not None
    assert asdict(shown.placement) | {"height_mm": 0} == {
        "page": 1,
        "x_mm": 20.0,
        "y_mm": 30.0,
        "width_mm": 70.0,
        "height_mm": 0,
    }
    with pytest.raises(ValueError, match="no stamp words"):
        preview(AGREEMENT, SignatureRequest(language="xx"), PERSON, NOW)
    with pytest.raises(PdfRefused, match="font"):
        preview(AGREEMENT, SignatureRequest(), simulated_credential("王小明"), NOW)


def an_authority() -> DummyTimeStamper:
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = certificates.Name([certificates.NameAttribute(NameOID.COMMON_NAME, "Example clock")])
    usage = certificates.ExtendedKeyUsage([ExtendedKeyUsageOID.TIME_STAMPING])
    held = (
        certificates.CertificateBuilder(name, name, key.public_key(), 7)
        .not_valid_before(NOW - timedelta(days=1))
        .not_valid_after(NOW + timedelta(days=1))
        .add_extension(usage, critical=True)
        .sign(key, hashes.SHA256())
    )
    der = serialization.Encoding.DER
    private = key.private_bytes(
        der, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()
    )
    return DummyTimeStamper(
        tsa_cert=x509.Certificate.load(held.public_bytes(der)),
        tsa_key=keys.PrivateKeyInfo.load(private),
    )


@pytest.fixture
def clock() -> Iterator[str]:
    authority = an_authority()

    class Answers(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            asked = tsp.TimeStampReq.load(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path == "/late":
                asked["nonce"] = 7
            self.send_response(200)
            self.end_headers()
            self.wfile.write(authority.request_tsa_response(asked).dump())

        def log_message(self, *_: object) -> None:
            pass

    server = HTTPServer(("127.0.0.1", 0), Answers)
    Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_port}"
    server.shutdown()


def test_an_authority_says_when_it_was_signed_or_nothing_is(clock):
    signed = sign(AGREEMENT, ASKED, MARIA, NOW, timestamps=TimestampAuthority(clock))
    [own] = verify(signed)
    assert own.timestamp is not None and own.timestamp.signer.name == "Example clock"
    [status] = judged(signed)
    stamp = status.timestamp_validity
    assert status.intact and stamp is not None and stamp.intact and stamp.valid
    with pytest.raises(TimestampUnavailable, match="another request"):
        sign(AGREEMENT, ASKED, MARIA, NOW, timestamps=TimestampAuthority(f"{clock}/late"))
    assert issubclass(PdfRefused, ValueError) and issubclass(TimestampUnavailable, RuntimeError)
