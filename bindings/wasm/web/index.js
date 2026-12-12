// Browser entry of document-svg. It loads no native addon and no Node.js
// module: the viewer runs conversion in a Web Worker from WebAssembly.
//
//   import { DocSvgViewer, BROWSER_PACKAGE_VERSION } from 'document-svg-browser'
//
// The generated module (web/pkg/document_svg_wasm.js) also exports
// capabilities(), build_info(), convert_document() and transform_svg() for a
// host that runs its own worker, and the annotation functions (index_document,
// resolve_annotations, hit_test, ...) declared in index.d.ts.
export { DocSvgViewer, default } from './docsvg-viewer.js?v=browser-viewer-5'
export {
  BROWSER_PACKAGE_VERSION,
  BROWSER_SOURCE_FORMATS,
  checkVersions,
  errorCode,
  normalizeKeys,
} from './docsvg-contract.js?v=browser-viewer-5'
