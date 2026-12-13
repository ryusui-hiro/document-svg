"""Python API for the Rust-powered document-svg converter."""

from __future__ import annotations

import json
import os
from os import PathLike
from typing import Any, Literal, TypedDict

from ._native import (
    __version__,
    _capabilities_json,
    _check_svg_json,
    _convert_bytes_json,
    _convert_json,
    _error_code,
    _preview_json,
    _prompt_json,
    _render_svg,
    _reverse_json,
    _svg_similarity,
    _transform_svg,
)

SupportLevel = Literal["supported", "approximate", "optional", "unsupported", "unverified"]
"""How far an operation, format or feature is available in a runtime."""

ErrorCode = Literal[
    "invalid_input",
    "unsupported_input",
    "limit_exceeded",
    "io",
    "pdf",
    "xml",
    "zip",
    "json",
    "invalid_argument",
    "unsupported_operation",
    "callback_failed",
    "cancelled",
    "version_mismatch",
    "internal",
]
"""Stable error codes, the same in every runtime (see ``error_code``)."""

SourceFormat = Literal["pdf", "docx", "xlsx", "pptx", "flat-opc"]
"""Formats ``convert_bytes`` reads from memory, as its report names them."""


class TextSpan(TypedDict):
    """A run of text with its box. ``x``, ``y``, ``width`` and ``height`` are in the
    span's own space; ``transform`` (a, b, c, d, e, f) maps it onto the page, in points,
    the same space as the page's ``view_box``."""

    text: str
    x: float
    y: float
    width: float
    height: float
    font_size: float
    transform: list[float]


class Provenance(TypedDict, total=False):
    converter: str
    version: str
    build_revision: str
    runtime: Literal["python"]
    schema_version: str
    source_sha256: str
    text_span_origin: Literal["converter", "svg-estimate"]


class _SourceReportFields(TypedDict, total=False):
    # Reader-specific diagnostics, e.g. the SXF sheet report.
    source_report: dict[str, Any]


class PageReport(_SourceReportFields):
    number: int
    svg: str
    width_points: float
    height_points: float
    node_count: int
    warning_count: int
    warnings: list[str]
    estimated_ir_bytes: int


class ConversionReport(TypedDict):
    converter: str
    version: str
    source: str
    source_format: str
    output_directory: str
    elapsed_ms: int
    input_bytes: int
    page_count: int
    largest_page_ir_bytes: int
    pages: list[PageReport]
    warnings: list[str]


class EditableSummary(TypedDict):
    """What ``reverse(..., editable=True)`` rebuilt, and what stayed a picture."""

    pages_rebuilt: int
    pages_kept_as_pictures: int
    shapes: int
    connectors: int
    text_boxes: int
    paragraphs: int
    cells: int
    tables: int
    images: int
    groups: int
    element_pictures: int
    background_pictures: int
    pages_with_pictures: list[int]
    picture_reasons: dict[str, int]
    approximations: dict[str, int]


class _ReverseReportFields(TypedDict):
    converter: str
    version: str
    source: str
    output: str
    output_format: str
    page_count: int
    input_bytes: int
    warnings: list[str]


class ReverseReport(_ReverseReportFields, total=False):
    editable: EditableSummary


class _PreviewPageFields(TypedDict):
    number: int
    svg: str
    width_points: float
    height_points: float
    node_count: int
    warning_count: int
    warnings: list[str]
    estimated_ir_bytes: int


class PreviewPage(_PreviewPageFields, _SourceReportFields, total=False):
    # Only with ``text_spans=True``.
    text_spans: list[TextSpan]
    text_spans_truncated: bool


class _PreviewReportFields(TypedDict):
    converter: str
    version: str
    source: str
    source_format: str
    elapsed_ms: int
    input_bytes: int
    page_count: int
    largest_page_ir_bytes: int
    pages: list[PreviewPage]
    warnings: list[str]
    needs_review: bool


class PreviewReport(_PreviewReportFields, total=False):
    # Only with ``text_spans=True``.
    partial: bool
    provenance: Provenance


class BytesPage(_PreviewPageFields, total=False):
    view_box: list[float]
    text_spans: list[TextSpan]
    text_spans_truncated: bool


class BytesConversionReport(TypedDict):
    converter: str
    version: str
    source: str
    source_format: SourceFormat
    elapsed_ms: int
    input_bytes: int
    page_count: int
    largest_page_ir_bytes: int
    pages: list[BytesPage]
    warnings: list[str]
    needs_review: bool
    partial: bool
    provenance: Provenance


class SvgCheck(TypedDict, total=False):
    """What ``check_svg`` found. ``ok`` is not proof of correctness; see ``limitations``."""

    ok: bool
    report: dict[str, Any]
    edits: dict[str, Any]
    unexpected_edits: list[str]
    protected: dict[str, Any]
    limitations: list[str]
    provenance: Provenance


class Frame(TypedDict):
    at_seconds: float
    notes: list[str]


class RenderedSvg(TypedDict, total=False):
    png: bytes
    width: int
    height: int
    frame: Frame


class SvgSimilarity(TypedDict, total=False):
    pixels: float
    alpha: float
    structure: float
    edges: float
    notes: list[str]
    width: int
    height: int
    svg_tokens: int
    frame: Frame
    drawing_png: bytes
    difference_png: bytes
    limitations: list[str]


class PromptResult(TypedDict, total=False):
    source: str
    source_format: str | None
    page_count: int
    mode: Literal["both", "svg", "text", "outline"]
    pages: list[dict[str, Any]]
    omitted: list[int]
    warnings: list[str]
    approx_tokens: int
    partial: bool
    text: str
    provenance: Provenance


class Capabilities(TypedDict):
    """What this package can do; see ``schemas/sdk-capabilities.schema.json``."""

    schema: Literal["document-svg/capabilities"]
    schema_version: str
    runtime: Literal["python"]
    package: dict[str, str]
    core: dict[str, str]
    operations: list[dict[str, Any]]
    input_formats: list[dict[str, Any]]
    unlisted_input_formats: SupportLevel
    output_formats: list[dict[str, Any]]
    limits: list[dict[str, Any]]
    error_codes: list[dict[str, Any]]
    notes: list[str]


def convert(
    input_path: str | PathLike[str],
    output_directory: str | PathLike[str],
    *,
    max_input_bytes: int | None = None,
    max_zip_entry_bytes: int | None = None,
    max_pages: int | None = None,
    max_xml_events: int | None = None,
    include_metadata: bool | None = None,
    precision: int | None = None,
    jobs: int | None = None,
    outline_embedded_pdf_text: bool | None = None,
    embed_drawio_source: bool | None = None,
    raster_tones: int | None = None,
    raster_fidelity: str | None = None,
    svgz: bool | None = None,
    stencil_paths: list[str] | None = None,
) -> ConversionReport:
    """Convert documents and technical formats into SVG pages written to disk.

    The conversion runs outside the Python GIL. Files are written to
    ``output_directory`` and the conversion manifest is returned as a dict.
    With ``svgz=True`` each page is written gzip-compressed as
    ``page-NNNN.svgz``.
    """

    report = _convert_json(
        input_path,
        output_directory,
        max_input_bytes=max_input_bytes,
        max_zip_entry_bytes=max_zip_entry_bytes,
        max_pages=max_pages,
        max_xml_events=max_xml_events,
        include_metadata=include_metadata,
        precision=precision,
        jobs=jobs,
        outline_embedded_pdf_text=outline_embedded_pdf_text,
        embed_drawio_source=embed_drawio_source,
        raster_tones=raster_tones,
        raster_fidelity=raster_fidelity,
        svgz=svgz,
        stencil_paths=stencil_paths,
    )
    return json.loads(report)


def reverse(
    input_path: str | PathLike[str],
    output_path: str | PathLike[str],
    *,
    max_input_bytes: int | None = None,
    max_pages: int | None = None,
    editable: bool | None = None,
) -> ReverseReport:
    """Package one SVG or a directory of SVG pages as Office, draw.io, CAD/CAM/3D, code, or image formats.

    By default SVG pages remain vector drawings, one picture per page. With ``editable=True``,
    PPTX, DOCX, XLSX and draw.io output is rebuilt as shapes, text, paragraphs and cells where
    the drawing allows; anything else stays a picture, and the report's ``editable`` entry and
    warnings say which. Original application semantic structures are not reconstructed either way.
    """

    report = _reverse_json(
        input_path,
        output_path,
        max_input_bytes=max_input_bytes,
        max_pages=max_pages,
        editable=editable,
    )
    return json.loads(report)


def preview(
    input_path: str | PathLike[str],
    *,
    max_svg_bytes: int | None = None,
    max_total_svg_bytes: int | None = None,
    max_input_bytes: int | None = None,
    max_zip_entry_bytes: int | None = None,
    max_pages: int | None = None,
    max_xml_events: int | None = None,
    include_metadata: bool | None = None,
    precision: int | None = None,
    jobs: int | None = None,
    outline_embedded_pdf_text: bool | None = None,
    embed_drawio_source: bool | None = None,
    raster_tones: int | None = None,
    raster_fidelity: str | None = None,
    stencil_paths: list[str] | None = None,
    text_spans: bool = False,
    max_page_text_spans: int | None = None,
    max_total_text_spans: int | None = None,
    max_total_text_bytes: int | None = None,
) -> PreviewReport:
    """Convert a supported document and return complete SVG page markup in memory for UI preview.

    Does not leave files on disk. Suitable for server-side rendering, API responses, and memory-constrained previews.

    When present, each page's ``source_report`` matches the reader diagnostics in
    ``conversion.json``. For SXF, its ``partial`` flag concerns omitted drawing elements,
    not the text-span limits below.

    With ``text_spans=True`` each page also lists its text with page geometry, estimated
    from the finished SVG (``provenance["text_span_origin"] == "svg-estimate"``). The
    ``max_*_text_*`` limits cut the list short; a page cut short has
    ``text_spans_truncated`` and the report ``partial``, while the SVG stays complete.
    """

    report = _preview_json(
        input_path,
        max_svg_bytes=max_svg_bytes,
        max_total_svg_bytes=max_total_svg_bytes,
        max_input_bytes=max_input_bytes,
        max_zip_entry_bytes=max_zip_entry_bytes,
        max_pages=max_pages,
        max_xml_events=max_xml_events,
        include_metadata=include_metadata,
        precision=precision,
        jobs=jobs,
        outline_embedded_pdf_text=outline_embedded_pdf_text,
        embed_drawio_source=embed_drawio_source,
        raster_tones=raster_tones,
        raster_fidelity=raster_fidelity,
        stencil_paths=stencil_paths,
        text_spans=text_spans,
        max_page_text_spans=max_page_text_spans,
        max_total_text_spans=max_total_text_spans,
        max_total_text_bytes=max_total_text_bytes,
    )
    return json.loads(report)


def transform(
    svg: str | bytes,
    *,
    minify: bool = False,
    monochrome: str | None = None,
    responsive: bool = False,
    precision: int | None = None,
    remove_metadata: bool = False,
    clean_paths: bool = False,
    strip_empty_groups: bool = False,
    style_classes: bool = False,
) -> str | bytes:
    """Transform, minify, recolor, scale, or sanitize an SVG document.

    If input is ``str``, returns transformed SVG as ``str``.
    If input is ``bytes``, returns transformed SVG as ``bytes``.
    """

    is_str = isinstance(svg, str)
    raw_bytes = svg.encode("utf-8") if is_str else bytes(svg)
    transformed_bytes = _transform_svg(
        raw_bytes,
        minify=minify,
        monochrome=monochrome,
        responsive=responsive,
        precision=precision,
        remove_metadata=remove_metadata,
        clean_paths=clean_paths,
        strip_empty_groups=strip_empty_groups,
        style_classes=style_classes,
    )
    if is_str:
        return bytes(transformed_bytes).decode("utf-8")
    return bytes(transformed_bytes)


def _svg_bytes(svg: str | bytes) -> bytes:
    if isinstance(svg, str):
        return svg.encode("utf-8")
    if isinstance(svg, (bytes, bytearray, memoryview)):
        return bytes(svg)
    raise TypeError("svg must be str or bytes")


def capabilities() -> Capabilities:
    """Return what this package can do: operations, input and output formats, limits and
    error codes, each with a support level and the reason when it is not ``supported``.

    The same table as ``docsvg capabilities --runtime python --json``.
    """

    return json.loads(_capabilities_json())


def error_code(error: BaseException | str) -> ErrorCode:
    """Return the stable error code of an exception raised by this package, or of an
    error message. Exceptions keep their types (``ValueError``, ``OSError``,
    ``RuntimeError``); core errors also carry the code as ``exception.code``. An argument
    this package refused before any work started is ``invalid_argument``.
    """

    if isinstance(error, BaseException):
        code = getattr(error, "code", None)
        if isinstance(code, str):
            return code  # type: ignore[return-value]
        found = _error_code(str(error))
        if found == "internal" and isinstance(error, (TypeError, ValueError)):
            return "invalid_argument"
        return found  # type: ignore[return-value]
    return _error_code(str(error))  # type: ignore[return-value]


def normalize_keys(value: Any, style: Literal["snake", "camel"] = "snake") -> Any:
    """Rewrite the keys of a JSON-like value in ``snake`` case (this package, the
    ``docsvg`` command and MCP) or ``camel`` case (Node.js and the browser). Values are
    left alone, so ids and error codes compare equal across runtimes."""

    if style not in ("snake", "camel"):
        raise ValueError("style must be 'snake' or 'camel'")

    def rename(key: str) -> str:
        if style == "camel":
            head, *rest = key.split("_")
            return head + "".join(part[:1].upper() + part[1:] for part in rest)
        return "".join(f"_{c.lower()}" if c.isupper() else c for c in key)

    def visit(item: Any) -> Any:
        if isinstance(item, dict):
            return {rename(key) if isinstance(key, str) else key: visit(inner) for key, inner in item.items()}
        if isinstance(item, list):
            return [visit(inner) for inner in item]
        return item

    return visit(value)


def convert_bytes(
    file_name: str,
    data: bytes | bytearray | memoryview,
    *,
    text_spans: bool = False,
    max_input_bytes: int | None = None,
    max_zip_entry_bytes: int | None = None,
    max_pages: int | None = None,
    max_xml_events: int | None = None,
    include_metadata: bool | None = None,
    precision: int | None = None,
    jobs: int | None = None,
    outline_embedded_pdf_text: bool | None = None,
    raster_tones: int | None = None,
    raster_fidelity: str | None = None,
    max_page_svg_bytes: int | None = None,
    max_total_svg_bytes: int | None = None,
    max_page_text_spans: int | None = None,
    max_total_text_spans: int | None = None,
    max_total_text_bytes: int | None = None,
) -> BytesConversionReport:
    """Convert a document held in memory, without temporary files.

    Reads PDF, Word, Excel and PowerPoint packages (with their macro-enabled and template
    variants) and Flat OPC; ``file_name`` only names the format. Any other format raises
    ``ValueError`` with code ``unsupported_input``: use ``convert`` or ``preview`` with a
    path. With ``text_spans=True`` each page lists its text with page geometry from the
    converter. The page-SVG limits fail the call (``limit_exceeded``); the text limits cut
    the list short and set ``partial``. Runs outside the GIL.
    """

    if not isinstance(data, (bytes, bytearray, memoryview)):
        raise TypeError("data must be bytes, bytearray or memoryview")
    report = _convert_bytes_json(
        file_name,
        bytes(data),
        text_spans=text_spans,
        max_input_bytes=max_input_bytes,
        max_zip_entry_bytes=max_zip_entry_bytes,
        max_pages=max_pages,
        max_xml_events=max_xml_events,
        include_metadata=include_metadata,
        precision=precision,
        jobs=jobs,
        outline_embedded_pdf_text=outline_embedded_pdf_text,
        raster_tones=raster_tones,
        raster_fidelity=raster_fidelity,
        max_page_svg_bytes=max_page_svg_bytes,
        max_total_svg_bytes=max_total_svg_bytes,
        max_page_text_spans=max_page_text_spans,
        max_total_text_spans=max_total_text_spans,
        max_total_text_bytes=max_total_text_bytes,
    )
    return json.loads(report)


def check_svg(
    svg: str | bytes,
    *,
    before: str | bytes | None = None,
    allow: list[str] | None = None,
    protect: bool = False,
    approve: list[tuple[float, float, float, float]] | None = None,
    protect_tolerance: int | None = None,
) -> SvgCheck:
    """Check SVG (or SVGZ) markup as ``docsvg check`` does: text that overflows its box,
    overlapping labels, clipped or missing references and malformed markup.

    With ``before``, also list what an edit changed by element id; ids not named in
    ``allow`` are reported as unexpected edits. With ``protect=True`` both versions are
    drawn and pixels that changed outside the ``approve`` rectangles (x, y, width,
    height in the SVG's own units) are reported. Runs outside the GIL.
    """

    if isinstance(before, (bytes, bytearray, memoryview)):
        before = bytes(before).decode("utf-8", errors="replace")
    return json.loads(
        _check_svg_json(
            _svg_bytes(svg),
            before=before,
            allow=allow,
            protect=protect,
            approve=[tuple(rect) for rect in approve] if approve else None,
            protect_tolerance=protect_tolerance,
        )
    )


def render_svg(svg: str | bytes, *, at: float | None = None) -> RenderedSvg:
    """Draw SVG (or SVGZ) markup to PNG with the bundled renderer. ``at`` picks the time,
    in seconds, of an animated drawing. Returns the PNG bytes and their size."""

    png, info = _render_svg(_svg_bytes(svg), at=at)
    result = json.loads(info)
    result["png"] = bytes(png)
    return result


def svg_similarity(
    svg: str | bytes,
    reference: str | PathLike[str] | bytes,
    *,
    at: float | None = None,
    difference_image: bool = False,
) -> SvgSimilarity:
    """Draw the SVG and score it against a reference picture (a path, or PNG/JPEG/WebP/BMP/
    GIF bytes) as ``docsvg similarity`` does: pixels, structure and edges, 0 to 1. The
    drawing is returned as ``drawing_png``, and with ``difference_image=True`` the
    differences as ``difference_png``. Read ``notes`` before trusting a high score."""

    if isinstance(reference, (bytes, bytearray, memoryview)):
        info, drawing, difference = _svg_similarity(
            _svg_bytes(svg), reference_bytes=bytes(reference), at=at, difference_image=difference_image
        )
    else:
        info, drawing, difference = _svg_similarity(
            _svg_bytes(svg), reference_path=os.fspath(reference), at=at, difference_image=difference_image
        )
    result = json.loads(info)
    result["drawing_png"] = bytes(drawing)
    if difference is not None:
        result["difference_png"] = bytes(difference)
    return result


def prompt(
    input_path: str | PathLike[str],
    *,
    mode: Literal["both", "svg", "text", "outline"] | None = None,
    format: Literal["xml", "markdown", "json"] | None = None,
    precision: int | None = None,
    pages: str | list[int] | None = None,
    max_tokens: int | None = None,
    keep_audio: bool = False,
    max_input_bytes: int | None = None,
    max_pages: int | None = None,
) -> PromptResult:
    """Read the pages of a file (an SVG or SVGZ, a folder of pages, or any document docsvg
    converts) for a language model, as ``docsvg prompt`` does: text with positions, shrunk
    SVG, or both, within ``max_tokens``. Pages left out to fit are listed in ``omitted``
    and set ``partial``. With ``format`` the rendered prompt text is in ``text``. A
    document is converted into a temporary folder first. Runs outside the GIL."""

    page_spec = pages if isinstance(pages, str) else None
    page_list = None if pages is None or isinstance(pages, str) else [int(page) for page in pages]
    return json.loads(
        _prompt_json(
            input_path,
            mode=mode,
            format=format,
            precision=precision,
            pages=page_spec,
            page_list=page_list,
            max_tokens=max_tokens,
            keep_audio=keep_audio,
            max_input_bytes=max_input_bytes,
            max_pages=max_pages,
        )
    )


__all__ = [
    "__version__",
    "BytesConversionReport",
    "BytesPage",
    "Capabilities",
    "ConversionReport",
    "EditableSummary",
    "ErrorCode",
    "Frame",
    "PageReport",
    "PreviewPage",
    "PreviewReport",
    "PromptResult",
    "Provenance",
    "RenderedSvg",
    "ReverseReport",
    "SourceFormat",
    "SupportLevel",
    "SvgCheck",
    "SvgSimilarity",
    "TextSpan",
    "capabilities",
    "check_svg",
    "convert",
    "convert_bytes",
    "error_code",
    "normalize_keys",
    "preview",
    "prompt",
    "render_svg",
    "reverse",
    "svg_similarity",
    "transform",
]
