"""Start the server's binary, fetching the release build for this system on first use."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BIN = ROOT / "bin"
SERVER = "eqinvoice-mcp"
SYSTEMS = {"win32": "pc-windows-msvc", "darwin": "apple-darwin", "linux": "unknown-linux-musl"}
MACHINES = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}
CHECKSUMS = "SHA256SUMS"
TIMEOUT = 60


def manifest() -> dict[str, str]:
    return json.loads((ROOT / ".claude-plugin" / "plugin.json").read_text(encoding="utf-8"))


def target(system: str = sys.platform, machine: str = platform.machine()) -> str:
    family, arch = SYSTEMS.get(system), MACHINES.get(machine.lower())
    if family is None or arch is None:
        raise SystemExit(f"no release build for {system} on {machine}")
    return f"{arch}-{family}"


def asset(version: str, triple: str) -> str:
    return f"{SERVER}-{version}-{triple}{'.exe' if 'windows' in triple else ''}"


def fetch(url: str) -> bytes:
    with urllib.request.urlopen(url, timeout=TIMEOUT) as response:
        return response.read()


def expected_digest(sums: str, file: str) -> str:
    for line in sums.splitlines():
        digest, _, listed = line.partition("  ")
        if listed.strip() == file:
            return digest.lower()
    raise SystemExit(f"{file} is not listed in {CHECKSUMS}")


def install(base: str, file: str, destination: Path) -> None:
    content = fetch(f"{base}/{file}")
    if hashlib.sha256(content).hexdigest() != expected_digest(
        fetch(f"{base}/{CHECKSUMS}").decode("utf-8"), file
    ):
        raise SystemExit(f"{file} does not match its {CHECKSUMS} entry")
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as handle:
        handle.write(content)
    Path(handle.name).chmod(0o755)
    os.replace(handle.name, destination)


def binary() -> Path:
    plugin = manifest()
    file = asset(plugin["version"], target())
    destination = BIN / file
    if not destination.is_file():
        base = f"{plugin['repository']}/releases/download/{plugin['version']}"
        try:
            install(base, file, destination)
        except OSError as error:
            raise SystemExit(f"could not fetch {base}/{file}: {error}") from error
    return destination


def main() -> None:
    server = str(binary())
    if os.name == "posix":
        os.execv(server, [server, *sys.argv[1:]])
    sys.exit(subprocess.call([server, *sys.argv[1:]]))


if __name__ == "__main__":
    main()
