export interface BrowserConvertOptions {
  /** Maximum compressed source size. Defaults to 64 MiB; hard maximum 256 MiB. */
  maxInputBytes?: number
  /** Maximum expanded PDF stream or ZIP part size. Defaults to 32 MiB. */
  maxZipEntryBytes?: number
  /** Maximum number of output pages. Defaults to 1,000. */
  maxPages?: number
  /** Maximum XML parser events. Defaults to 2,000,000. */
  maxXmlEvents?: number
  includeMetadata?: boolean
  /** SVG coordinate precision from 1 to 12. Defaults to 4. */
  precision?: number
  /** PDF font outlines can improve appearance while removing searchable text. */
  outlineEmbeddedPdfText?: boolean
  /** Gray levels a traced raster image keeps, black included, from 1 to 16. Defaults to 8. */
  rasterTones?: number
  /** How closely a traced raster image follows its source: 'standard' (default) or 'high', which is closer in a file about two thirds larger. */
  rasterFidelity?: 'standard' | 'high'
  /** Maximum SVG bytes for one page. Defaults to 16 MiB. */
  maxPageSvgBytes?: number
  /** Maximum combined SVG bytes. Defaults to 128 MiB. */
  maxTotalSvgBytes?: number
  /** Maximum searchable text spans per page. Defaults to 5,000. */
  maxPageTextSpans?: number
  /** Maximum searchable text spans across the document. Defaults to 50,000. */
  maxTotalTextSpans?: number
  /** Maximum searchable text bytes across the document. Defaults to 8 MiB. */
  maxTotalTextBytes?: number
}

export interface BrowserSvgPage {
  number: number
  svg: string
  widthPoints: number
  heightPoints: number
  nodeCount: number
  warningCount: number
  warnings: string[]
  estimatedIrBytes: number
  textSpans: BrowserTextSpan[]
}

export interface BrowserTextSpan {
  text: string
  x: number
  y: number
  width: number
  height: number
  fontSize: number
  /** SVG affine matrix [a, b, c, d, e, f]. */
  transform: [number, number, number, number, number, number]
}

export interface BrowserConversionReport {
  converter: string
  version: string
  source: string
  sourceFormat: 'pdf' | 'docx' | 'xlsx' | 'pptx'
  elapsedMs: number
  inputBytes: number
  pageCount: number
  largestPageIrBytes: number
  warnings: string[]
}

export type PageCallback = (page: BrowserSvgPage) => void

/**
 * Synchronous conversion entry point exported by the generated WASM module.
 * Always call from a Worker; PDF and Office parsing are CPU intensive.
 */
export declare function convert_document(
  fileName: string,
  bytes: Uint8Array,
  options: BrowserConvertOptions,
  onPage: PageCallback,
): BrowserConversionReport

export interface VisualSpecComposeOptions {
  /** A JSON array of changes ({"op": "set_text" | "set_theme" | "add_element" | ...}) applied first. */
  changes?: string
  /** Draw a marked placeholder for a picture that cannot be loaded instead of refusing the spec. */
  allowMissingAssets?: boolean
  includeMetadata?: boolean
  /** SVG coordinate precision from 1 to 12. Defaults to 3. */
  precision?: number
}

export interface VisualSpecDiagnostic {
  severity: 'error' | 'warning'
  /** Such as undefined-id, unresolved-asset, invalid-coordinate, text-overflow. */
  code: string
  /** JSON Pointer into the spec, or "line L column C". */
  path: string
  element?: string
  message: string
  hint?: string
}

export interface VisualSpecCapability {
  format: 'svg' | 'sidecar' | 'png' | 'pdf' | 'pptx'
  /** False here for png, pdf and pptx: they are written by the native exporter. */
  available: boolean
  runs: 'everywhere' | 'native'
  fidelity: string
  editable: string
  note: string
}

export interface VisualSpecComposition {
  ok: boolean
  /** The spec as drawn, after the changes, as JSON text. */
  spec?: string
  svg?: string
  /** Ids, frames, text, relations, connector ends, assets and input data. */
  sidecar?: Record<string, unknown>
  diagnostics: VisualSpecDiagnostic[]
  /** Image elements drawn as placeholders. */
  placeholders: string[]
  timings?: { validate_ms: number; layout_ms: number; svg_ms: number }
  capabilities: VisualSpecCapability[]
}

/**
 * Check, lay out and draw a visual spec as SVG with its sidecar. Pictures
 * must be data: URIs in the browser. A spec with errors returns ok: false.
 */
export declare function compose_visual_spec(
  specJson: string,
  options?: VisualSpecComposeOptions,
): VisualSpecComposition

/** The JSON Schema of visual spec version 1.0. */
export declare function visual_spec_schema(): string
