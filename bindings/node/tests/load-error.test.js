const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')
const { pathToFileURL } = require('node:url')

const { describe: explainOn, TAGS } = require('../load-error.js')
const root = path.join(__dirname, '..')
const config = require('../package.json')

/** A copy of the package as npm installs it, without a native module. */
function installWithoutNative(t, name = 'document-svg') {
  const project = mkdtempSync(path.join(os.tmpdir(), 'docsvg-load-'))
  t.after(() => rmSync(project, { recursive: true, force: true }))
  const folder = path.join(project, 'node_modules', name)
  mkdirSync(folder, { recursive: true })
  for (const file of ['index.js', 'native.js', 'load-error.js']) cpSync(path.join(root, file), path.join(folder, file))
  writeFileSync(path.join(folder, 'package.json'), JSON.stringify({ ...config, name }))
  return project
}

function loadIn(project, name = 'document-svg') {
  const program = `try { require(${JSON.stringify(name)}); console.log('{}') } catch (e) { console.log(JSON.stringify({ code: e.code, message: e.message, cause: String(e.cause) })) }`
  return JSON.parse(execFileSync(process.execPath, ['-e', program], { cwd: project, encoding: 'utf8' }))
}

/** The tag of this machine, as the error names it. */
function thisSystem(error, name = 'document-svg') {
  return TAGS.find((tag) => error.message.includes(`${name}-${tag},`))
}

test('a missing native package is named with the command that adds it', (t) => {
  const error = loadIn(installWithoutNative(t))
  assert.equal(error.code, 'DOCSVG_NATIVE_PACKAGE_MISSING')
  const system = thisSystem(error)
  assert.ok(system, error.message)
  assert.match(error.message, /--omit=optional/)
  assert.ok(error.message.includes(`npm install --no-save document-svg-${system}@${config.version}`), error.message)
  assert.match(error.cause, /native binding/i)
})

test('the GitHub Packages mirror names its own scoped package', (t) => {
  const name = '@ryusui-hiro/document-svg'
  const error = loadIn(installWithoutNative(t, name), name)
  assert.ok(thisSystem(error, name), error.message)
})

test('node_modules copied from another system is recognized', (t) => {
  const project = installWithoutNative(t)
  const system = thisSystem(loadIn(project))
  const other = TAGS.find((tag) => tag !== system)
  const folder = path.join(project, 'node_modules', `document-svg-${other}`)
  mkdirSync(folder)
  writeFileSync(path.join(folder, 'package.json'), '{}')
  const error = loadIn(project)
  assert.equal(error.code, 'DOCSVG_NATIVE_PACKAGE_MISSING')
  assert.match(error.message, new RegExp(`holds the build for ${other} instead`))
})

test('a native module that cannot be loaded keeps the reason of the system', (t) => {
  const project = installWithoutNative(t)
  const system = thisSystem(loadIn(project))
  const folder = path.join(project, 'node_modules', `document-svg-${system}`)
  mkdirSync(folder)
  writeFileSync(path.join(folder, 'package.json'), JSON.stringify({ version: config.version, main: 'broken.node' }))
  writeFileSync(path.join(folder, 'broken.node'), 'not a native module')
  const error = loadIn(project)
  assert.equal(error.code, 'DOCSVG_NATIVE_LOAD_FAILED')
  assert.match(error.message, /is installed but did not load/)
  assert.match(error.message, /broken\.node/)
})

test('an unsupported system is told what else works', () => {
  for (const system of ['linux-arm-gnu', 'freebsd-x64', 'win32-ia32-msvc', 'linux-riscv64-musl']) {
    const { code, message } = explainOn(system, { has: () => false })
    assert.equal(code, 'DOCSVG_UNSUPPORTED_PLATFORM')
    assert.ok(message.includes(`no ready-made build for ${system}`), message)
    assert.match(message, /WebAssembly/)
  }
  // StackBlitz and similar report linux x64 but cannot load native modules.
  assert.equal(explainOn('linux-x64-gnu', { has: () => true, inBrowser: true }).code, 'DOCSVG_UNSUPPORTED_PLATFORM')
})

test('the loader knows the systems that are built', () => {
  const targets = {
    'x86_64-apple-darwin': 'darwin-x64',
    'aarch64-apple-darwin': 'darwin-arm64',
    'x86_64-pc-windows-msvc': 'win32-x64-msvc',
    'aarch64-pc-windows-msvc': 'win32-arm64-msvc',
    'x86_64-unknown-linux-gnu': 'linux-x64-gnu',
    'aarch64-unknown-linux-gnu': 'linux-arm64-gnu',
    'x86_64-unknown-linux-musl': 'linux-x64-musl',
    'aarch64-unknown-linux-musl': 'linux-arm64-musl',
  }
  assert.deepEqual(config.napi.targets.map((target) => targets[target]).sort(), [...TAGS].sort())
})

test('ES modules import the functions by name', () => {
  const program = `import { preview, convert } from ${JSON.stringify(pathToFileURL(path.join(root, 'index.js')).href)}; console.log(typeof preview, typeof convert)`
  const output = execFileSync(process.execPath, ['--input-type=module', '-e', program], { encoding: 'utf8' })
  assert.equal(output.trim(), 'function function')
})

test('every file the package needs to load is published', () => {
  for (const file of ['index.js', 'native.js', 'load-error.js']) {
    assert.ok(config.files.includes(file), file)
    readFileSync(path.join(root, file))
  }
})
