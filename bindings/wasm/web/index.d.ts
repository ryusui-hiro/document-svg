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

/**
 * The formats `convert_document` reads from memory, as its report names them:
 * PDF, Word, Excel and PowerPoint packages (including their macro-enabled and
 * template variants) and Flat OPC single-XML Office files. Every other format
 * needs a native runtime; `capabilities()` says which.
 */
export type BrowserSourceFormat = 'pdf' | 'docx' | 'xlsx' | 'pptx' | 'flat-opc'

export interface BrowserConversionReport {
  converter: string
  version: string
  source: string
  sourceFormat: BrowserSourceFormat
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

/** How far a workspace measurement can be trusted. */
export type WorkspaceExactness = 'exact' | 'approximate' | 'unknown'

export interface WorkspaceApplyResult {
  ok: boolean
  /** The workspace after the call, as JSON text, when it was applied. */
  workspace?: string
  /** The new revision, the diff by element id, layout warnings and the task report. */
  applied?: {
    revision: number
    diff: Record<string, unknown>
    diagnostics: VisualSpecDiagnostic[]
    task?: Record<string, unknown>
  }
  /** Why nothing changed: {error: 'conflict', expected_revision, revision, since} or {error: 'rejected', diagnostics}. */
  error?: Record<string, unknown>
  message?: string
}

/**
 * Apply one call ({expected_revision, units, actor, ops} as JSON text) to a
 * visual workspace (JSON text). A call on another revision is a conflict and
 * changes nothing.
 */
export declare function workspace_apply(workspaceJson: string, callJson: string): WorkspaceApplyResult

/** Answer geometry queries (a JSON array of {query: ...}); each says its exactness. */
export declare function workspace_query(
  workspaceJson: string,
  queriesJson: string,
): Array<Record<string, unknown> & { query: string; exactness: WorkspaceExactness; units: string }>

/** Draw the scene as SVG with its element list and task report. */
export declare function workspace_render(
  workspaceJson: string,
  options?: {
    region?: { x: number; y: number; width: number; height: number }
    image?: boolean
    structure?: boolean
    limit?: number
  },
): Record<string, unknown> & { revision: number; svg?: string }

/** Apply the log again to its base and say whether the scene and SVG are the same. */
export declare function workspace_replay(
  workspaceJson: string,
): { matches: boolean; steps: number; revision: number; divergence?: Record<string, unknown> }

/** The JSON Schema of visual workspace version 1.0. */
export declare function workspace_schema(): string

/** Support levels used throughout the capability table. */
export type CapabilitySupport = 'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'

/** Runtimes the capability table describes. */
export type CapabilityRuntime = 'native' | 'node' | 'python' | 'wasm' | 'cli' | 'mcp'

/**
 * What the browser build can do. The same table as `docsvg capabilities
 * --runtime wasm --json`, with camelCase keys; see
 * `schemas/sdk-capabilities.schema.json`.
 */
export interface BrowserCapabilities {
  schema: 'document-svg/capabilities'
  schemaVersion: string
  runtime: 'wasm'
  package: { name: string; version: string }
  core: { name: string; version: string; buildRevision: string; revisionSource: string }
  operations: Array<{
    id: string
    status: CapabilitySupport
    access: 'direct' | 'command' | 'tool' | 'none'
    entryPoint: string | null
    inputs: string[]
    outputs: string[]
    temporaryFiles: boolean
    reason: string | null
    alternatives: CapabilityRuntime[]
  }>
  inputFormats: Array<{
    id: string
    label: string
    extensions: string[]
    category: string
    tier: string | null
    routes: { path: CapabilitySupport; bytes: CapabilitySupport }
    convertible: CapabilitySupport
    textPositions: CapabilitySupport
    semanticInfo: CapabilitySupport
    reasons: string[]
  }>
  unlistedInputFormats: CapabilitySupport
  outputFormats: Array<{
    id: string
    extensions: string[]
    operation: string
    kind: string
    status: CapabilitySupport
    outputAsImage: CapabilitySupport
    outputAsEditableShapes: CapabilitySupport
    reasons: string[]
  }>
  limits: Array<{ name: string; default: number; hardMaximum: number | null; unit: string; appliesTo: string[] }>
  errorCodes: Array<{ code: BrowserErrorCode; messagePrefix: string | null; description: string }>
  notes: string[]
}

/** Versions of the WebAssembly module and the core it was built from. */
export interface BrowserBuildInfo {
  packageName: string
  packageVersion: string
  coreVersion: string
  /** Source revision of the build, or `"unknown"`. */
  buildRevision: string
  schemaVersion: string
}

/** Exported by the generated WASM module: the capability table. */
export declare function capabilities(): BrowserCapabilities

/** Exported by the generated WASM module: versions to check against the glue. */
export declare function build_info(): BrowserBuildInfo

export interface BrowserTransformOptions {
  minify?: boolean
  monochrome?: string
  responsive?: boolean
  /** Decimal places, 0 to 12. */
  precision?: number
  removeMetadata?: boolean
  cleanPaths?: boolean
  stripEmptyGroups?: boolean
  styleClasses?: boolean
}

/** Exported by the generated WASM module: `docsvg transform` for one SVG string. */
export declare function transform_svg(svg: string, options?: BrowserTransformOptions): string

/**
 * Exported by the generated WASM module: a PDF, DOCX, XLSX or PPTX from
 * memory described for anchoring annotations (see the "Anchors and
 * annotations" guide and schemas/1.0). Options are those of
 * `convert_document` plus `documentId`, `includeSvg` and `maxElementsPerPage`.
 */
export declare function index_document(
  fileName: string,
  bytes: Uint8Array,
  options?: BrowserConvertOptions & { documentId?: string; includeSvg?: boolean; maxElementsPerPage?: number },
): BrowserIndexedDocument

/** What `index_document` returns: the manifest and one element index per page. */
export interface BrowserIndexedDocument {
  manifest: Record<string, unknown>
  pages: Array<{ elements: Record<string, unknown>; svg?: string }>
}

/** A coordinate space of a page. */
export type AnnotationSpace = 'page-pt' | 'normalized' | 'svg-user' | 'pixel' | 'source'

/** The CSS size of a drawn page and its device pixel ratio, for pixel coordinates. */
export interface AnnotationViewport {
  width: number
  height: number
  devicePixelRatio?: number
}

/** Exported by the generated WASM module: an annotation sidecar checked against schema 1.0 and, with a document, its targets. */
export declare function validate_annotations(
  annotations: unknown,
  document?: BrowserIndexedDocument | null,
): { valid: boolean; annotations: number; errors: number; warnings: number; issues: Array<Record<string, unknown>> }

/** Exported by the generated WASM module: each annotation resolved, orphaned, ambiguous, stale or invalid. */
export declare function resolve_annotations(annotations: unknown, document: BrowserIndexedDocument): Array<Record<string, unknown>>

/** Exported by the generated WASM module: the elements under a point of a page, topmost first. */
export declare function hit_test(
  document: BrowserIndexedDocument,
  pageId: string,
  x: number,
  y: number,
  options?: { space?: AnnotationSpace; viewport?: AnnotationViewport; includeGroups?: boolean },
): { page: string; point: [number, number]; hits: Array<Record<string, unknown>> }

/** Exported by the generated WASM module: a point taken from one coordinate space of a page to another. */
export declare function map_point(
  document: BrowserIndexedDocument,
  pageId: string,
  x: number,
  y: number,
  from: AnnotationSpace,
  to: AnnotationSpace,
  options?: { viewport?: AnnotationViewport },
): [number, number]

/** Exported by the generated WASM module: an SVG of one page's resolved annotations, separate from the page. */
export declare function render_annotation_overlay(
  document: BrowserIndexedDocument,
  pageId: string,
  annotations: unknown,
  options?: { compose?: boolean; labels?: boolean },
): string

/** Exported by the generated WASM module: annotations carried from one revision to another. */
export declare function reanchor_annotations(
  annotations: unknown,
  before: BrowserIndexedDocument,
  after: BrowserIndexedDocument,
): Array<Record<string, unknown>>

/** Exported by the generated WASM module: annotations as JSON Lines, W3C Web Annotation, COCO or YOLO. */
export declare function export_annotations(
  annotations: unknown,
  document: BrowserIndexedDocument,
  format: 'jsonl' | 'w3c' | 'coco' | 'yolo',
): { format: string; content: string; files?: Record<string, string>; warnings: string[] }

/** Exported by the generated WASM module: model or rule proposals added without overwriting what a person made or decided. */
export declare function merge_annotation_candidates(
  annotations: unknown,
  candidates: unknown,
  expectedRevision?: number,
): { annotations: Record<string, unknown>; report: Record<string, unknown> }

/** Exported by the generated WASM module: an inspection recipe checked (shape, step types, references, types, units, limits). */
export declare function validate_recipe(
  recipe: unknown,
  variables?: Record<string, unknown>,
): { valid: boolean; errors: number; warnings: number; unsupportedSteps?: string[]; issues: Array<Record<string, unknown>> }

/** Options of plan_recipe and dry_run_recipe. */
export interface BrowserRecipePlanOptions {
  variables?: Record<string, unknown>
  /** Answers of external steps: { stepId, modelId, inputsDigest, observation, output }. */
  external?: Array<Record<string, unknown>>
  annotations?: unknown
  runId?: string
  parentRunId?: string
}

/** Exported by the generated WASM module: an inspection recipe planned on indexed documents (one, or by role); changes nothing. */
export declare function plan_recipe(
  recipe: unknown,
  documents: BrowserIndexedDocument | Record<string, BrowserIndexedDocument>,
  options?: BrowserRecipePlanOptions,
): Record<string, unknown>

/** Exported by the generated WASM module: plan_recipe and what applying it to the sidecar would change. */
export declare function dry_run_recipe(
  recipe: unknown,
  documents: BrowserIndexedDocument | Record<string, BrowserIndexedDocument>,
  options?: BrowserRecipePlanOptions,
): { run: Record<string, unknown>; dryRun: Record<string, unknown> | null }

/** Exported by the generated WASM module: a planned run applied to a sidecar, each operation once, after checking revisions. */
export declare function apply_recipe(
  run: unknown,
  annotations: unknown,
  documents: BrowserIndexedDocument | Record<string, BrowserIndexedDocument>,
  policy?: { allow?: Array<'add' | 'update' | 'conflict'>; maxOperations?: number; allowDraft?: boolean },
): { annotations: Record<string, unknown>; report: Record<string, unknown> }

/** Exported by the generated WASM module: a stored run planned again from what it recorded, and compared. */
export declare function replay_recipe(
  run: unknown,
  recipe: unknown,
  documents: BrowserIndexedDocument | Record<string, BrowserIndexedDocument>,
): { runId: string; reproduced: boolean; differences: string[]; run: Record<string, unknown> }

/** Exported by the generated WASM module: a recipe package without its demonstration logs unless asked. */
export declare function export_recipe(recipePackage: unknown, includeDemonstrations?: boolean): Record<string, unknown>

/** Exported by the generated WASM module: completion, unresolved and wrong targets, and corrections over runs. */
export declare function recipe_metrics(runs: unknown[], options?: { expectations?: unknown[]; annotations?: unknown[] }): Record<string, unknown>

/** A command outcome: applied, a duplicate of a request already applied, or rejected with a code. */
export interface SessionOutcome {
  requestId: string
  status: 'applied' | 'duplicate' | 'rejected'
  events: Array<Record<string, unknown>>
  rejection?: { code: string; message: string; expected?: unknown; actual?: unknown }
}

/** Exported by the generated WASM module: source, rendition and display identities of a document. */
export declare function session_identity(document: unknown): Record<string, unknown>

/** Exported by the generated WASM module: open a document for a host page (schemas/1.0/session.schema.json). */
export declare function open_session(
  document: unknown,
  options: {
    sessionId: string
    permissions: { level: 'read-only' | 'select-only' | 'review' | 'edit'; pages?: string[]; outputs?: string[] }
    createdAt?: string
    expiresAt?: string
    runtime?: string
    annotations?: unknown
  },
): Record<string, unknown>

/** Exported by the generated WASM module: apply one command to a session without changing the input. */
export declare function apply_session_command(
  session: unknown,
  command: unknown,
  document?: unknown,
): { session: Record<string, unknown>; outcome: SessionOutcome }

/** Exported by the generated WASM module: apply commands in order. */
export declare function replay_session(
  session: unknown,
  commands: unknown,
  document?: unknown,
): { session: Record<string, unknown>; outcomes: SessionOutcome[] }

/** Exported by the generated WASM module: re-create a session on a document; decisions from another display are listed, not applied. */
export declare function reopen_session(
  previous: unknown,
  document: unknown,
  options: unknown,
): {
  session: Record<string, unknown>
  report: {
    sameSource: boolean
    sameDisplay: boolean
    decisions: number
    currentDecisions: string[]
    needsRespecify: string[]
    restored: string[]
    recovered: number
  }
}

/** Exported by the generated WASM module: check a session, command, list of commands or event. */
export declare function validate_session(
  value: unknown,
  kind?: 'session' | 'command' | 'commands' | 'event',
  document?: unknown,
): { kind: string; valid: boolean; issues: string[] }

/** Stable error codes, the same in every runtime. */
export type BrowserErrorCode =
  | 'invalid_input'
  | 'unsupported_input'
  | 'limit_exceeded'
  | 'io'
  | 'pdf'
  | 'xml'
  | 'zip'
  | 'json'
  | 'invalid_argument'
  | 'unsupported_operation'
  | 'callback_failed'
  | 'cancelled'
  | 'version_mismatch'
  | 'internal'

/** Where the viewer finds its worker and WebAssembly files. */
export interface DocSvgAssetConfig {
  /**
   * Base URL the files are served under, such as `/static/docsvg/web/`.
   * `workerUrl` defaults to `<basePath>docsvg-worker.js` and `wasmUrl` to
   * `<basePath>pkg/document_svg_wasm_bg.wasm`. Default: the folder of
   * `docsvg-viewer.js`.
   */
  basePath?: string | URL
  /** URL of `docsvg-worker.js`; it must be same-origin. */
  workerUrl?: string | URL
  /** URL of `document_svg_wasm_bg.wasm`, served as `application/wasm`. */
  wasmUrl?: string | URL
}

/** `detail` of the `docsvg-ready` event: the worker loaded the module. */
export interface DocSvgReadyDetail {
  source: string
  versions: BrowserBuildInfo
}

/** `detail` of the `docsvg-page` event: one page is shown. */
export interface DocSvgPageDetail {
  source: string
  number: number
  widthPoints: number
  heightPoints: number
  warnings: string[]
  textSpanCount: number
}

/** `detail` of the `docsvg-done` event. */
export interface DocSvgDoneDetail {
  source: string
  report: BrowserConversionReport
}

/** `detail` of the `docsvg-error` event. */
export interface DocSvgErrorDetail {
  source: string | null
  code: BrowserErrorCode
  message: string
  /** Pages already shown before the failure. */
  pagesShown: number
}

/**
 * `detail` of the `docsvg-close` event: the document was released. With
 * `reason: 'disconnected'` the element has already left the document, so the
 * event reaches listeners on the element itself, not on `document`.
 */
export interface DocSvgCloseDetail {
  source: string | null
  reason: 'closed' | 'disconnected'
  /** True when conversion was still running. */
  cancelled: boolean
}

/** `detail` of the `docsvg-replace` event: a new document replaced one. */
export interface DocSvgReplaceDetail {
  previous: string | null
  source: string
  /** True when the previous conversion was still running. */
  cancelled: boolean
}

/** Events `<docsvg-viewer>` dispatches; they bubble and cross the shadow root. */
export interface DocSvgViewerEventMap {
  'docsvg-ready': CustomEvent<DocSvgReadyDetail>
  'docsvg-page': CustomEvent<DocSvgPageDetail>
  'docsvg-done': CustomEvent<DocSvgDoneDetail>
  'docsvg-error': CustomEvent<DocSvgErrorDetail>
  'docsvg-close': CustomEvent<DocSvgCloseDetail>
  'docsvg-replace': CustomEvent<DocSvgReplaceDetail>
}

/** The `<docsvg-viewer>` element. */
export declare class DocSvgViewer extends HTMLElement {
  /** Conversion options; see `BrowserConvertOptions`. */
  options: BrowserConvertOptions
  /** Where the worker and WebAssembly files are. Set before `openFile`. */
  assets: DocSvgAssetConfig
  /** Convert and show a document, replacing the current one. */
  openFile(file: File | Blob & { name: string }): Promise<void>
  /** Stop any conversion and release the document's pages and Blob URLs. */
  close(): void
  addEventListener<K extends keyof DocSvgViewerEventMap>(
    type: K,
    listener: (this: DocSvgViewer, event: DocSvgViewerEventMap[K]) => unknown,
    options?: boolean | AddEventListenerOptions,
  ): void
  addEventListener(type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions): void
}

/** Version of this browser package: the glue expects a module and core of this version. */
export declare const BROWSER_PACKAGE_VERSION: string

/** The formats read from memory, in the order the capability table lists them. */
export declare const BROWSER_SOURCE_FORMATS: readonly BrowserSourceFormat[]

/** The stable error code of an error message (by the prefix the core writes), or `internal`. */
export declare function errorCode(message: string): BrowserErrorCode

/** Rewrite keys in `camel` case (browser and Node.js) or `snake` case (CLI, MCP and Python). */
export declare function normalizeKeys<T = unknown>(value: unknown, style: 'camel' | 'snake'): T

/** Compare the glue's version with what the module reports. */
export declare function checkVersions(
  expected: string,
  info: BrowserBuildInfo,
): { ok: boolean; mismatches: Array<{ component: 'package' | 'core'; expected: string; actual: string }> }
