// What the browser package reports the same way as every other runtime of
// document-svg: error codes, key naming and versions. The values follow
// tests/fixtures/sdk-capabilities/contract.json, which a test checks.

/** Version of this browser package. The worker refuses a module of another version. */
export const BROWSER_PACKAGE_VERSION = '2.3.0'

/** Formats `convert_document` reads from memory, as its report names them. */
export const BROWSER_SOURCE_FORMATS = Object.freeze(['pdf', 'docx', 'xlsx', 'pptx', 'flat-opc'])

const MESSAGE_PREFIXES = [
  ['invalid input: ', 'invalid_input'],
  ['unsupported input: ', 'unsupported_input'],
  ['safety limit exceeded: ', 'limit_exceeded'],
  ['I/O error: ', 'io'],
  ['PDF error: ', 'pdf'],
  ['XML error: ', 'xml'],
  ['ZIP error: ', 'zip'],
  ['JSON error: ', 'json'],
]

/** The stable error code of an error message, by the prefix the core writes. */
export function errorCode(message) {
  const text = String(message ?? '')
  for (const [prefix, code] of MESSAGE_PREFIXES) {
    if (text.startsWith(prefix)) return code
  }
  return 'internal'
}

function camel(key) {
  return key.replace(/_([a-z0-9])/g, (_, letter) => letter.toUpperCase())
}

function snake(key) {
  return key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`)
}

/**
 * Rewrite the keys of a JSON-like value in `camel` case (browser, Node.js)
 * or `snake` case (`docsvg ... --json`, MCP, Python). Values are left alone.
 */
export function normalizeKeys(value, style) {
  if (style !== 'camel' && style !== 'snake') throw new TypeError("style must be 'camel' or 'snake'")
  const rename = style === 'camel' ? camel : snake
  const visit = (item) => {
    if (Array.isArray(item)) return item.map(visit)
    if (item && typeof item === 'object') {
      return Object.fromEntries(Object.entries(item).map(([key, inner]) => [rename(key), visit(inner)]))
    }
    return item
  }
  return visit(value)
}

/**
 * Compare the version the glue expects with what the WebAssembly module
 * reports (`build_info()`): the module's package and its core must match.
 */
export function checkVersions(expected, info) {
  const mismatches = []
  if (info?.packageVersion !== expected) {
    mismatches.push({ component: 'package', expected, actual: String(info?.packageVersion) })
  }
  if (info?.coreVersion !== expected) {
    mismatches.push({ component: 'core', expected, actual: String(info?.coreVersion) })
  }
  return { ok: mismatches.length === 0, mismatches }
}

/** The message of a version mismatch, for an error event. */
export function versionMismatchMessage(result) {
  return `version mismatch: ${result.mismatches
    .map((item) => `${item.component} is ${item.actual}, the glue expects ${item.expected}`)
    .join('; ')}`
}
