'use strict'

// Says why the native module did not load. Used by index.js only.

const { existsSync, readFileSync } = require('fs')
const { name, version, optionalDependencies = {} } = require('./package.json')

const HELP = 'https://ryusui-hiro.github.io/document-svg/installation.html#platforms'
const SYSTEMS = 'Windows, macOS and Linux (glibc and musl), each on x64 and arm64'
const TAGS = [
  'darwin-x64',
  'darwin-arm64',
  'linux-x64-gnu',
  'linux-x64-musl',
  'linux-arm64-gnu',
  'linux-arm64-musl',
  'win32-x64-msvc',
  'win32-arm64-msvc',
]

function linuxLibc() {
  try {
    if (readFileSync('/usr/bin/ldd', 'utf8').includes('musl')) return 'musl'
  } catch {
    // Small images have no ldd; the report below knows as well.
  }
  try {
    const report = process.report.getReport()
    if (report.header.glibcVersionRuntime) return 'gnu'
    if (report.sharedObjects.some((file) => file.includes('ld-musl-') || file.includes('libc.musl-'))) return 'musl'
  } catch {
    // No report: assume the more common one.
  }
  return 'gnu'
}

/** The system this process runs on, as the native packages name it. */
function currentSystem() {
  const { platform, arch } = process
  if (platform === 'linux') return `linux-${arch}-${linuxLibc()}`
  if (platform === 'win32') return `win32-${arch}-msvc`
  return `${platform}-${arch}`
}

function installed(tag) {
  try {
    require.resolve(`${name}-${tag}/package.json`)
    return true
  } catch {
    // Built from source, the module lies next to this file instead.
    return existsSync(`${__dirname}/document-svg.${tag}.node`)
  }
}

/** The messages of an error and its causes that are not "file not found". */
function loadFailures(error) {
  const messages = []
  for (let cause = error && error.cause; cause; cause = cause.cause) {
    const message = String(cause.message || cause)
    if (!message.startsWith('Cannot find module') && !messages.includes(message)) messages.push(message)
  }
  return messages
}

function describe(system, { error, has = installed, inBrowser = Boolean(process.versions.webcontainer) }) {
  const wanted = `${name}-${system}`
  if (inBrowser || !TAGS.includes(system)) {
    return {
      code: 'DOCSVG_UNSUPPORTED_PLATFORM',
      message:
        `document-svg has no ready-made build for ${inBrowser ? 'Node.js inside a browser (WebContainer)' : system}. ` +
        `Ready-made builds: ${SYSTEMS}. ` +
        `For PDF, Word, Excel and PowerPoint, the WebAssembly build runs on any system. ` +
        `See ${HELP}`,
    }
  }
  if (!has(system)) {
    const others = TAGS.filter((tag) => tag !== system && has(tag))
    const cause = others.length
      ? `node_modules holds the build for ${others.join(', ')} instead, so it was installed on or for another system. ` +
        'Run `npm ci` or `npm install` on this one instead of copying node_modules.'
      : 'It is an optional dependency: install without `--omit=optional` or `--no-optional`. ' +
        'If the lockfile leaves it out (https://github.com/npm/cli/issues/4828), ' +
        'delete node_modules and package-lock.json and run `npm install` again.'
    return {
      code: 'DOCSVG_NATIVE_PACKAGE_MISSING',
      message:
        `The package ${wanted}, which holds document-svg for this system, is not installed. ${cause} ` +
        `To add only this package: npm install --no-save ${wanted}@${optionalDependencies[wanted] || version}. ` +
        `If a bundler built this program, keep document-svg out of the bundle. See ${HELP}`,
    }
  }
  const failures = loadFailures(error)
  return {
    code: 'DOCSVG_NATIVE_LOAD_FAILED',
    message:
      `${wanted} is installed but did not load on ${system}` +
      `${failures.length ? `: ${failures.join(' / ')}` : ''}. ` +
      `Check the system requirements at ${HELP}`,
  }
}

/** The error index.js throws for one of native.js; the original is its cause. */
function explain(error) {
  const { code, message } = describe(currentSystem(), { error })
  const explained = new Error(message)
  explained.code = code
  explained.cause = error
  return explained
}

module.exports = { describe, explain, TAGS }
