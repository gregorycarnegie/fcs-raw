"""Camera RAW decoding, editing, metadata and export."""

from collections.abc import Mapping, Sequence
from datetime import datetime
from os import PathLike
from typing import Any, Literal, TypeAlias, TypedDict

from typing_extensions import Buffer

Recipe: TypeAlias = Mapping[str, Any] | str | None
Depth: TypeAlias = Literal[8, 16, "f32"]
Region: TypeAlias = tuple[int, int, int, int]
Place: TypeAlias = tuple[float, float]
Intent: TypeAlias = Literal["relative", "perceptual", "saturation", "absolute"]
Redact: TypeAlias = Sequence[Literal["location", "identifiers"]]
Keep: TypeAlias = Literal["all", "rights", "nothing"]

class Gps(TypedDict, total=False):
    latitude: float
    longitude: float
    altitude: float

class RawError(Exception): ...
class UnrecognizedError(RawError): ...
class UnsupportedError(RawError): ...
class TooLargeError(RawError): ...
class DamagedError(RawError): ...
class CancelledError(RawError): ...
class ChangedError(RawError): ...

def inspect(data: bytes) -> dict[str, Any]: ...
def metadata(data: bytes) -> dict[str, Any]: ...
def capabilities(data: bytes) -> dict[str, Any]: ...
def updated(
    data: bytes,
    *,
    recipe: Recipe = None,
    fields: Mapping[str, Any] = {},
    taken: datetime | str | None = ...,
    shift: int = ...,
    offset: int | None = None,
    gps: Gps | None = ...,
    credentials: Literal["refuse", "remove", "keep"] = "refuse",
    redact: Redact = (),
) -> bytes: ...

class Image:
    @property
    def width(self) -> int: ...
    @property
    def height(self) -> int: ...
    @property
    def shape(self) -> tuple[int, int, int]: ...
    def __buffer__(self, flags: int, /) -> memoryview: ...

class Cancel:
    def __init__(self) -> None: ...
    def set(self) -> None: ...
    def clear(self) -> None: ...

class Photo:
    def __init__(self, data: bytes) -> None: ...
    def size(self, recipe: Recipe = None, longest: int | None = None) -> tuple[int, int]: ...
    def samples(self) -> Image: ...
    def ticket(self) -> int: ...
    def set_profile(self, dcp: bytes | None) -> None: ...
    def set_lens(
        self,
        file: bytes | None,
        *,
        lens: str | None = None,
        focal_length: float | None = None,
        aperture: float | None = None,
        distance: float | None = None,
        crop_factor: float | None = None,
        straighten: bool = False,
    ) -> None: ...
    def set_lut(self, cube: bytes | None, name: str = "") -> None: ...
    def set_alpha(self, name: str, mask: Buffer | None) -> None: ...
    def find(
        self,
        recipe: Recipe,
        kind: Literal["profile", "lens", "lut"],
        files: Sequence[bytes],
        **options: Any,
    ) -> dict[str, Any]: ...
    def check(self, recipe: Recipe = None) -> dict[str, Any]: ...
    def recorded(self, recipe: Recipe = None) -> dict[str, Any]: ...
    def as_shot(self) -> dict[str, float] | None: ...
    def grey_card(self, area: tuple[float, float, float, float], recipe: Recipe = None) -> Any: ...
    def to_upright(self, place: Place, recipe: Recipe = None) -> Place: ...
    def scopes(
        self,
        recipe: Recipe = None,
        *,
        longest: int | None = None,
        region: Region | None = None,
        space: str = "srgb",
        cancel: Cancel | None = None,
        ticket: int | None = None,
    ) -> dict[str, Any]: ...
    def proof(
        self,
        icc: bytes,
        recipe: Recipe = None,
        *,
        longest: int | None = None,
        region: Region | None = None,
        cancel: Cancel | None = None,
        ticket: int | None = None,
        intent: Intent = "relative",
        black_point: bool = True,
        paper: bool = False,
        display: str = "srgb",
        far: float = 2.0,
        paint: tuple[int, int, int] | None = None,
    ) -> tuple[Image, Image]: ...
    def dng(
        self,
        *,
        compress: bool = False,
        lens: bool = False,
        keep: Keep = "all",
        redact: Redact = (),
    ) -> bytes: ...
    def render(
        self,
        recipe: Recipe = None,
        *,
        longest: int | None = None,
        region: Region | None = None,
        space: str = "srgb",
        depth: Depth = 8,
        cancel: Cancel | None = None,
        ticket: int | None = None,
    ) -> Image: ...
    def export(
        self,
        format: Literal["jpeg", "png", "tiff", "jxl", "exr"],
        recipe: Recipe = None,
        *,
        longest: int | None = None,
        region: Region | None = None,
        space: str = "srgb",
        icc: bytes | None = None,
        cancel: Cancel | None = None,
        quality: int | None = None,
        compress: bool | None = None,
        bits: Literal[8, 16, 32] | None = None,
        keep: Keep | None = None,
        redact: Redact = (),
        profile: bool | None = None,
        chroma: Literal["full", "half_width", "half"] | None = None,
        progressive: bool = False,
        gain_map: float | None = None,
        intent: Intent | None = None,
        black_point: bool | None = None,
    ) -> bytes: ...

class Sidecar:
    def __init__(self, photo: str | PathLike[str]) -> None: ...
    @property
    def path(self) -> str: ...
    def read(self) -> dict[str, Any]: ...
    def change(self, *, recipe: Recipe = None, fields: Mapping[str, Any] | None = None) -> None: ...
    def save(self) -> None: ...
