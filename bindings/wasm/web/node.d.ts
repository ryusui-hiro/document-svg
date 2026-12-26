import type { BrowserConversionReport, BrowserConvertOptions, BrowserSvgPage, BrowserTextSpan } from './index.js'

export interface NodeConvertOptions extends BrowserConvertOptions {
  /** Return each page's text geometry as `textSpans` (default false). */
  textSpans?: boolean
}

export interface NodeSvgPage extends Omit<BrowserSvgPage, 'textSpans'> {
  /** Present when `textSpans` was set. */
  textSpans?: BrowserTextSpan[]
}

export interface NodeConversionReport extends BrowserConversionReport {
  pages: NodeSvgPage[]
  /** True when the document or any page has a conversion warning. */
  needsReview: boolean
}

/**
 * Convert a PDF, Word, Excel or PowerPoint file held in memory with the
 * WebAssembly build, on any system Node.js 18 or newer runs on. The
 * conversion blocks the event loop; run it in a worker thread on a server.
 */
export declare function convertBytes(
  fileName: string,
  bytes: Uint8Array,
  options?: NodeConvertOptions | null,
): Promise<NodeConversionReport>
