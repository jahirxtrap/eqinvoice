from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import Any

from eqinvoice import Issued

Labels = dict[str, Any]

@dataclass(frozen=True)
class ImageLogo:
    """A picture, and optionally its version for one ink."""

    path: Path
    one_ink_path: Path | None = ...

class Layout(StrEnum):
    PAGE = "page"
    TICKET = "ticket"

@dataclass(frozen=True)
class MarkLogo:
    """A mark of straight shapes and a name in its own typeface, both read from SVG files."""

    mark: Path
    name: Path
    font: Path
    name_size: float = ...
    gap: float = ...

Logo = ImageLogo | MarkLogo

def default_labels() -> Labels:
    """The Spanish words the SRI prints."""

def read_labels(path: Path) -> Labels:
    """A labels file of the same shape as the default one."""

def render(
    issued: Issued, layout: Layout = ..., logo: Logo | None = ..., labels: Labels | None = ...
) -> bytes:
    """The printed copy of an authorized voucher (RIDE), as a PDF."""
