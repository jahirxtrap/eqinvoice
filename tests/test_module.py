from __future__ import annotations

import copy
import pickle
from collections.abc import Iterator
from dataclasses import FrozenInstanceError, asdict, replace
from datetime import UTC, date, datetime, timedelta
from decimal import Decimal
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread
from typing import Any

import eqinvoice
import pytest
from eqinvoice import (
    AnyVoucher,
    Authorization,
    Buyer,
    BuyerKind,
    CredentialProblem,
    CredentialRefused,
    Environment,
    Issued,
    Issuer,
    Payment,
    PaymentForm,
    SimulatedRegistry,
    SimulatedSri,
    SriRegistry,
    SriUnavailable,
    SriWebServices,
    Taxpayer,
    Voucher,
    VoucherInvalid,
    VoucherKind,
    access_key,
    batch,
    build,
    details,
    issued_between,
    period_sales,
    price_line,
    read,
    read_credential,
    read_voucher,
    sign,
    sign_voucher,
    simulated_credential,
    usable,
    validate,
)
from eqinvoice.ride import ImageLogo, Layout, MarkLogo, default_labels, read_labels, render

CRATE = Path(__file__).resolve().parent.parent / "crates" / "eqinvoice"
FIXTURES = CRATE / "tests" / "fixtures"
DOCUMENTS = FIXTURES / "documents"
RUC = "1790011223001"
DAY = date(2026, 10, 27)
NOW = datetime.now(UTC)


def an_issuer(**overrides: Any) -> Issuer:
    return replace(
        Issuer("ACME COMERCIAL S.A.S.", RUC, "AV. UNIVERSITARIA 10-20, LOJA", True), **overrides
    )


def an_invoice(sequential: int = 7, **overrides: Any) -> Voucher:
    fields: dict[str, Any] = {
        "kind": VoucherKind.INVOICE,
        "environment": Environment.TEST,
        "access_key": access_key(
            DAY, VoucherKind.INVOICE, RUC, Environment.TEST, "001", "001", sequential
        ),
        "establishment": "001",
        "point": "001",
        "sequential": sequential,
        "establishment_address": "AV. UNIVERSITARIA 10-20, LOJA",
        "issued_on": DAY,
        "buyer": Buyer(BuyerKind.CEDULA, "1104680135", "Ana Perez & Hijos", "ana@example.com"),
        "lines": (price_line("SKU-1", "Café (500 g)", Decimal("2"), Decimal("5"), "4"),),
        "payments": (Payment(PaymentForm.WITH_FINANCIAL_SYSTEM, Decimal("11.50")),),
    }
    return Voucher(**{**fields, **overrides})


def signed(voucher: AnyVoucher) -> bytes:
    return sign_voucher(voucher, an_issuer(), simulated_credential(), NOW)


def issued(voucher: AnyVoucher) -> Issued:
    sri = SimulatedSri()
    assert sri.send(signed(voucher)).received
    answer = sri.authorize(voucher.access_key)
    assert answer is not None
    return read(answer.record)


def a_taxpayer(**overrides: Any) -> Taxpayer:
    office = eqinvoice.Establishment("001", "LOJA / LOJA / SUCRE", "ACME", True, True)
    held = Taxpayer(RUC, "ACME", True, "RIMPE", False, False, False, "VENTA", (office,))
    return replace(held, **overrides)


@pytest.mark.parametrize("kind", list(VoucherKind))
def test_every_kind_reads_and_builds_the_document_kept(kind):
    kept = (DOCUMENTS / f"{kind}.xml").read_bytes()
    voucher = read_voucher(kept)
    held = read((DOCUMENTS / f"{kind}-record.xml").read_text(encoding="utf-8"))
    assert voucher.kind == kind and held.voucher == voucher
    assert build(voucher, held.issuer) == kept
    assert render(held).startswith(b"%PDF") and render(held, Layout.TICKET).startswith(b"%PDF")


def test_a_voucher_is_a_frozen_dataclass_with_its_totals():
    voucher = an_invoice()
    assert voucher.number == "001-001-000000007" and voucher.party == voucher.buyer
    assert (voucher.subtotal, voucher.vat, voucher.total) == (
        Decimal("10.00"),
        Decimal("1.50"),
        Decimal("11.50"),
    )
    assert replace(voucher, sequential=8).number == "001-001-000000008"
    assert asdict(voucher)["buyer"]["kind"] == "cedula"
    assert voucher in {voucher} and copy.deepcopy(voucher) == voucher
    assert pickle.loads(pickle.dumps(voucher)) == voucher
    with pytest.raises(FrozenInstanceError):
        voucher.point = "002"  # type: ignore[misc]


def test_a_code_is_an_enumeration_that_is_its_text():
    assert PaymentForm("20") is PaymentForm.WITH_FINANCIAL_SYSTEM
    assert f"{Environment.TEST}" == "test" and VoucherKind.INVOICE == "invoice"
    with pytest.raises(ValueError):
        PaymentForm("05")


def test_a_value_of_another_type_says_which_field_it_is():
    wrong: dict[str, Any] = {"quantity": "2"}
    line = replace(an_invoice().lines[0], **wrong)
    with pytest.raises(TypeError, match=r"Line\.quantity"):
        build(an_invoice(lines=(line,)), an_issuer())
    with pytest.raises(TypeError, match=r"Issuer\.ruc"):
        build(an_invoice(), an_issuer(ruc=None))


def test_an_amount_no_voucher_carries_is_a_value_error():
    most = Decimal("9" * 28)
    with pytest.raises(ValueError):
        price_line("1", "x", most, most, "4")
    line = replace(an_invoice().lines[0], subtotal=most)
    with pytest.raises(ValueError, match=r"Line\.subtotal"):
        build(an_invoice(lines=(line, line)), an_issuer())
    with pytest.raises(ValueError):
        _ = an_invoice(lines=(line, line)).total


def test_what_is_read_belongs_to_the_modules_own_classes():
    held = issued(an_invoice())
    assert type(held) is Issued and type(held.voucher) is Voucher
    assert type(held.voucher.payments[0].form) is PaymentForm
    assert held.authorized_at.utcoffset() == timedelta(hours=-5)
    assert held.total == Decimal("11.50") and held.tip == Decimal("0")


def test_every_failure_raises_its_own_error():
    with pytest.raises(VoucherInvalid):
        signed(an_invoice(lines=()))
    with pytest.raises(VoucherInvalid):
        validate(VoucherKind.INVOICE, b"<factura/>")
    with pytest.raises(VoucherInvalid):
        read_voucher(b"no es xml")
    with pytest.raises(CredentialRefused) as wrong:
        read_credential(FIXTURES / "two-keys.p12", "otra")
    assert wrong.value.problem is CredentialProblem.UNREADABLE and str(wrong.value)
    with pytest.raises(CredentialRefused) as late:
        usable(simulated_credential(), NOW + timedelta(days=365 * 20))
    assert late.value.problem is CredentialProblem.OUT_OF_DATE
    with pytest.raises(SriUnavailable):
        SriRegistry(timeout=2, host="http://127.0.0.1:9").find(RUC)
    assert issubclass(VoucherInvalid, ValueError) and issubclass(SriUnavailable, RuntimeError)


def test_a_signature_opens_and_says_whose_it_is():
    credential = read_credential(FIXTURES / "two-keys.p12", "fixture-password")
    held = details(credential)
    assert held.valid_from < NOW < held.valid_until and credential.certificate[:1] == b"\x30"
    assert details(simulated_credential("Prueba, S.A.")).subject == "Prueba, S.A."
    assert simulated_credential() == simulated_credential()
    unsigned = (DOCUMENTS / "invoice.xml").read_bytes()
    assert read_voucher(sign(unsigned, credential, NOW)) == read_voucher(unsigned)


def test_the_simulated_sri_authorizes_by_the_clock_it_is_given():
    at = datetime(2026, 11, 7, 3, 0, tzinfo=UTC)
    sri = SimulatedSri(clock=lambda: at)
    voucher = an_invoice()
    assert sri.authorize(voucher.access_key) is None
    sri.send(signed(voucher))
    answer = sri.authorize(voucher.access_key)
    assert isinstance(answer, Authorization) and answer.authorized_at == at
    taken = sri.send(signed(an_invoice()))
    assert taken.number_taken and not taken.received and not taken.already_there


def test_a_lote_comes_back_by_each_vouchers_key():
    vouchers = [an_invoice(sequential) for sequential in (7, 8)]
    key = access_key(DAY, VoucherKind.INVOICE, RUC, Environment.TEST, "001", "900", 1)
    sri = SimulatedSri()
    assert sri.send(batch([signed(held) for held in vouchers], RUC, key)).received
    assert list(sri.authorize_batch(key)) == [held.access_key for held in vouchers]


def test_the_vouchers_of_a_period_add_up():
    vouchers = [an_invoice(), an_invoice(8, issued_on=date(2026, 11, 1))]
    since, until = date(2026, 10, 1), date(2026, 10, 31)
    assert issued_between(iter(vouchers), since, until) == (vouchers[0],)
    sales = period_sales(iter(vouchers), since, until)
    assert (sales.invoices, sales.vat, sales.rates[0].gross) == (1, Decimal("1.50"), Decimal("10"))


def test_a_registry_names_the_issuer():
    registry = SimulatedRegistry(a_taxpayer(category="NEGOCIO POPULAR"))
    assert registry.find("0") is None
    taxpayer = registry.find(RUC)
    assert taxpayer is not None and taxpayer.head_office == taxpayer.establishment("001")
    issuer = taxpayer.issuer(trade_name="Acme Shop")
    assert issuer.popular_business and issuer.trade_name == "Acme Shop"
    with pytest.raises(VoucherInvalid):
        a_taxpayer(withholding_agent=True).issuer()


def test_a_copy_takes_its_logo_and_its_labels(tmp_path):
    held = issued(an_invoice())
    plain = render(held)
    mark = MarkLogo(
        FIXTURES / "mark.svg", FIXTURES / "name.svg", FIXTURES / "PlusJakartaSans-ExtraBold.ttf"
    )
    assert b"PlusJakartaSans-ExtraBold" in render(held, logo=mark)
    assert b"PlusJakartaSans-ExtraBold" not in plain
    labels = default_labels()
    assert read_labels(CRATE / "labels" / "es.json") == labels
    labels["documents"]["invoice"] = "BOLETA"
    assert b"BOLETA" in render(held, labels=labels) and b"FACTURA" in plain
    with pytest.raises(ValueError, match="nada.png"):
        render(held, logo=ImageLogo(tmp_path / "nada.png"))
    with pytest.raises(ValueError):
        render(held, labels={"documents": {}})


@pytest.fixture
def reception() -> Iterator[tuple[str, list[str]]]:
    asked: list[str] = []

    class Answering(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            asked.append(f"{self.path} {self.headers['User-Agent']}")
            self.rfile.read(int(self.headers["Content-Length"]))
            body = (
                b"<e><RespuestaRecepcionComprobante><estado>RECIBIDA</estado>"
                b"</RespuestaRecepcionComprobante></e>"
            )
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *arguments: object) -> None:
            pass

    with HTTPServer(("127.0.0.1", 0), Answering) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        yield f"http://127.0.0.1:{server.server_port}", asked
        server.shutdown()


def test_the_web_services_answer_at_another_host(reception):
    host, asked = reception
    sri = SriWebServices(Environment.TEST, timeout=5, host=host)
    assert sri.send(b"<factura/>").received and sri.environment is Environment.TEST
    assert "RecepcionComprobantesOffline eqinvoice/" in asked[0]
