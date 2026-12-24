from __future__ import annotations

import hashlib
import importlib.util
import json
import tomllib
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parent.parent
AUTHOR = "jahirtrap"
REPOSITORY = "https://github.com/jahirxtrap/eqinvoice"
PLUGIN = ROOT / "plugin"
SERVER_ICON = ROOT / "crates" / "mcp" / "icon.svg"
SETTINGS = ("EQINVOICE_BOOK", "EQINVOICE_P12", "EQINVOICE_P12_PASSWORD", "EQINVOICE_TSA")
LAUNCHER = "${CLAUDE_PLUGIN_ROOT}/launch.py"
LINUX = "x86_64-unknown-linux-musl"


def _json(path: Path) -> dict[str, Any]:
    return json.loads(path.read_text(encoding="utf-8"))


def _toml(path: Path) -> dict[str, Any]:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _launcher() -> Any:
    spec = importlib.util.spec_from_file_location("launch", PLUGIN / "launch.py")
    assert spec is not None and spec.loader is not None
    launcher = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(launcher)
    return launcher


PROJECT = _toml(ROOT / "pyproject.toml")["project"]
VERSION = _toml(ROOT / "Cargo.toml")["workspace"]["package"]["version"]
MARKETPLACE = _json(ROOT / ".claude-plugin" / "marketplace.json")
MANIFEST = _json(PLUGIN / ".claude-plugin" / "plugin.json")
LAUNCHED = _json(PLUGIN / ".mcp.json")["mcpServers"]
launch = _launcher()


def test_the_marketplace_lists_the_plugin_once():
    assert MARKETPLACE["name"] == PROJECT["name"]
    assert MARKETPLACE["owner"]["name"] == AUTHOR
    assert [plugin["name"] for plugin in MARKETPLACE["plugins"]] == [PROJECT["name"]]


def test_the_manifest_matches_its_entry_and_the_package():
    entry = MARKETPLACE["plugins"][0]
    assert MANIFEST["name"] == entry["name"] == PROJECT["name"]
    assert MANIFEST["version"] == entry["version"] == VERSION
    assert "version" in PROJECT["dynamic"]
    assert MANIFEST["description"] == entry["description"]
    assert MANIFEST["keywords"] == entry["tags"]
    assert MANIFEST["author"]["name"] == AUTHOR
    assert MANIFEST["repository"] == MANIFEST["homepage"] == REPOSITORY
    assert entry["source"] == "./plugin"


def test_the_plugin_shows_the_servers_icon():
    assert MANIFEST["icon"] == "./assets/icon.svg"
    assert (PLUGIN / MANIFEST["icon"]).read_bytes() == SERVER_ICON.read_bytes()


def test_the_plugin_launches_the_server_with_its_settings():
    server = LAUNCHED[PROJECT["name"]]
    assert server["command"] == "uv" and server["args"][-1] == LAUNCHER
    assert sorted(server["env"]) == sorted(SETTINGS)
    asked = {f"${{user_config.{key}}}" for key in MANIFEST["userConfig"]}
    assert set(server["env"].values()) == asked


@pytest.mark.parametrize(
    ("system", "machine", "file"),
    (
        ("linux", "x86_64", f"eqinvoice-mcp-1.0.0-{LINUX}"),
        ("darwin", "arm64", "eqinvoice-mcp-1.0.0-aarch64-apple-darwin"),
        ("win32", "AMD64", "eqinvoice-mcp-1.0.0-x86_64-pc-windows-msvc.exe"),
    ),
)
def test_each_system_has_its_own_binary(system, machine, file):
    assert launch.asset("1.0.0", launch.target(system, machine)) == file


def test_a_system_without_a_binary_is_told_so():
    with pytest.raises(SystemExit, match="riscv64"):
        launch.target("linux", "riscv64")


def test_only_the_binary_the_release_signed_for_is_installed(tmp_path, monkeypatch):
    released = {"base/server": b"binary"}
    monkeypatch.setattr(launch, "fetch", released.__getitem__)
    destination = tmp_path / "bin" / "server"
    released["base/SHA256SUMS"] = f"{hashlib.sha256(b'other').hexdigest()}  server\n".encode()
    with pytest.raises(SystemExit, match="does not match"):
        launch.install("base", "server", destination)
    assert not destination.exists()
    released["base/SHA256SUMS"] = f"{hashlib.sha256(b'binary').hexdigest()}  server\n".encode()
    launch.install("base", "server", destination)
    assert destination.read_bytes() == b"binary"
    assert [held.name for held in destination.parent.iterdir()] == ["server"]


def test_the_release_builds_every_binary_the_launcher_asks_for():
    workflows = ROOT / ".github" / "workflows"
    built = (workflows / "ci.yml").read_text(encoding="utf-8")
    for system in launch.SYSTEMS:
        for machine in launch.MACHINES:
            assert f"target: {launch.target(system, machine)}" in built
    assert f"server/{launch.SERVER}-" in built
    assert launch.CHECKSUMS in (workflows / "release.yml").read_text(encoding="utf-8")
