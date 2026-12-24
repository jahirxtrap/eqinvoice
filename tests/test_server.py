from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from importlib import metadata
from pathlib import Path
from typing import Any

import pytest

SCRIPT = Path(sys.executable).with_name("eqinvoice-mcp")
FIXTURES = Path(__file__).parent.parent / "crates/eqinvoice/tests/fixtures"
OWN_SIGNATURE = {
    "EQINVOICE_P12": str(FIXTURES / "two-keys.p12"),
    "EQINVOICE_P12_PASSWORD": "fixture-password",
}
TOOLS = {
    "check_voucher",
    "configure_issuer",
    "discard_draft",
    "draft_credit_note",
    "draft_debit_note",
    "draft_invoice",
    "draft_purchase_settlement",
    "draft_remission_guide",
    "draft_withholding",
    "forget_client",
    "forget_extra_field",
    "issue_draft",
    "keep_extra_field",
    "list_clients",
    "list_drafts",
    "list_extra_fields",
    "list_vouchers",
    "look_up_taxpayer",
    "preview_pdf_signature",
    "register_client",
    "show_issuer",
    "sign_pdf",
    "summarize_sales",
    "verify_pdf",
}


class Client:
    def __init__(self, server: subprocess.Popen[str]) -> None:
        self.server = server
        self.asked = 0

    def tell(self, message: dict[str, Any]) -> None:
        assert self.server.stdin is not None
        self.server.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.server.stdin.flush()

    def ask(self, method: str, **params: Any) -> dict[str, Any]:
        self.asked += 1
        self.tell({"id": self.asked, "method": method, "params": params})
        assert self.server.stdout is not None
        answer = json.loads(self.server.stdout.readline())
        assert answer["id"] == self.asked
        return answer["result"]

    def call(self, tool: str, **arguments: Any) -> dict[str, Any]:
        return self.ask("tools/call", name=tool, arguments=arguments)


@contextmanager
def serving(**settings: str) -> Iterator[Client]:
    with subprocess.Popen(
        [SCRIPT],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        env={**os.environ, **settings},
    ) as server:
        client = Client(server)
        hello = client.ask(
            "initialize",
            protocolVersion="2025-06-18",
            capabilities={},
            clientInfo={"name": "tests", "version": "1"},
        )
        assert hello["serverInfo"]["version"] == metadata.version("eqinvoice")
        client.tell({"method": "notifications/initialized"})
        yield client
        assert server.stdin is not None
        server.stdin.close()
        assert server.wait(timeout=10) == 0


@pytest.fixture
def client(tmp_path) -> Iterator[Client]:
    with serving(EQINVOICE_BOOK=str(tmp_path / "book"), **OWN_SIGNATURE) as client:
        yield client


def test_the_package_serves_every_tool_with_its_shape(client):
    tools = {tool["name"]: tool for tool in client.ask("tools/list")["tools"]}
    assert set(tools) == TOOLS
    for tool in tools.values():
        assert tool["description"] and tool["outputSchema"]["type"] == "object"
        assert "properties" in tool["inputSchema"]
    for binding in ("issue_draft", "sign_pdf"):
        assert tools[binding]["annotations"]["destructiveHint"] is True
    for reading in ("list_clients", "verify_pdf"):
        assert tools[reading]["annotations"]["readOnlyHint"] is True


def test_a_client_is_kept_and_a_refusal_says_why(client):
    kept = client.call("register_client", identification="1104680135", name="Ana Perez")
    assert kept["structuredContent"]["kind"] == "cedula"
    listed = client.call("list_clients")
    assert listed["structuredContent"]["result"] == [kept["structuredContent"]]
    refused = client.call("show_issuer")
    assert refused["isError"] and "configure it first" in refused["content"][0]["text"]
    unread = client.call("summarize_sales", since="ayer", until="2026-12-01")
    assert unread["isError"] and unread["content"][0]["text"].startswith("since ")


def test_a_pdf_is_previewed_signed_and_verified_without_a_book(tmp_path):
    agreement = tmp_path / "deal.pdf"
    agreement.write_bytes((FIXTURES / "pdf" / "agreement.pdf").read_bytes())
    with serving(EQINVOICE_BOOK="", EQINVOICE_TSA="", **OWN_SIGNATURE) as client:
        shown = client.call("preview_pdf_signature", document=str(agreement), language="es")
        preview = shown["structuredContent"]["preview"]
        assert shown["structuredContent"]["signer"]["name"] == "Persona De Prueba"
        signed = client.call("sign_pdf", preview=preview)["structuredContent"]
        assert Path(signed["document"]) == tmp_path / "deal-signed.pdf"
        found = client.call("verify_pdf", document=signed["document"])["structuredContent"]
        assert found == {"preview": False, "signatures": [signed["signature"]]}
        assert signed["signature"]["integrity"] == "intact"
        needing = client.call("list_clients")
        assert needing["isError"] and "EQINVOICE_BOOK" in needing["content"][0]["text"]
