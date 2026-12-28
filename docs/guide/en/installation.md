# Installation

Install document-svg for the place you will call it from; each package contains the whole converter.

You need only one of the packages below. No package needs Rust to be installed, except building from source and the Rust crate itself.

## Before you begin {#before}

| Package | Needs | Tested on |
|---|---|---|
| Command `docsvg` (release download) | Nothing | Windows, macOS, Linux (x64 and Arm64) |
| Python | Python 3.10 or newer | Windows, macOS 11+, Linux with glibc 2.28+ (x64 and Arm64) |
| Node.js | Node.js 18 or newer | Windows, macOS, Linux with glibc or musl (x64 and Arm64) |
| Rust crate | Rust 1.89 or newer (stable) | Any platform Rust supports |

Versions, older systems and what to do on others are in [Systems with a ready-made build](#platforms). Nothing else is required: there are no system libraries, fonts, Office installations or browsers to install, and document-svg never downloads anything at run time.

## Quick install {#quick}

Pick the place you will call it from. The sections below explain each one, how to check it and what to do when it fails.

<!-- tabs -->
### Python

```bash
python -m pip install document-svg
```

### Node.js

```bash
npm install document-svg
```

### Rust

```bash
cargo add document-svg
```

### Command line

```bash
cargo install document-svg --locked
```

Without Rust, download a ready-made file instead, as in [Download a ready-made file](#cli-release).
<!-- /tabs -->

## Systems with a ready-made build {#platforms}

On these systems nothing is compiled and Rust is not needed. Every row holds for x64 and Arm64.

| System | Node.js package | Python package | Command |
|---|---|---|---|
| Windows | 10, Server 2016 or newer | 10, Server 2016 or newer | 10, Server 2016 or newer |
| macOS (Apple silicon and Intel) | 11 or newer | 11 or newer | 11 or newer |
| Linux with glibc (Ubuntu, Debian, RHEL, Amazon Linux) | glibc 2.17 or newer | glibc 2.28 or newer | Any version |
| Linux with musl (Alpine) | musl 1.2 | musl 1.2, in releases after 2.4.0 | Any version |

Node.js and Python have requirements of their own, which are often higher: the official Node.js 18 and later, for example, needs glibc 2.28.

> [!NOTE]
> Up to 2.4.0 the Node.js package and the command need the Microsoft Visual C++ Redistributable (2015 or later) on Windows. Most PCs have it; Windows containers and fresh installations do not, and there the message is `The specified module could not be found` or `VCRUNTIME140.dll was not found`. Later releases need nothing.

### Check your system {#platforms-check}

```bash
node -p "process.platform + ' ' + process.arch"   # such as "linux x64"
python -c "import platform; print(platform.platform())"
ldd --version                                      # Linux: glibc and its version, or musl
```

Then install the package and convert a file on the system you will deploy to, not only on your own computer. Releases after 2.4.0 are checked this way before they are published: the packages are installed by npm and pip on each system in the table, for Linux also in the oldest images above, and convert PDF, Word, Excel, PowerPoint, draw.io and DXF files. The published packages are installed and tried again every week.

### Install for another system {#platforms-other}

npm and pip choose the build for the computer they run on. When you prepare a deployment on a different one, for example a Linux function on a Mac, name the target:

```bash
npm install --os=linux --cpu=arm64 --libc=musl document-svg      # on Alpine; glibc for the others
python -m pip install --platform manylinux_2_28_aarch64 --only-binary=:all: --target package document-svg
```

pnpm and Yarn have the setting `supportedArchitectures` for this. With Docker, install inside the image instead and keep `node_modules` out of the build context ([Docker recipe](recipe-docker.md)).

### Other systems {#platforms-none}

There is no ready-made build for 32-bit systems (32-bit Raspberry Pi OS, 32-bit Node.js on Windows), FreeBSD, Android, RISC-V and Node.js inside a browser (StackBlitz). These work there:

- **PDF, Word, Excel and PowerPoint in Node.js:** the WebAssembly package, a file of each [GitHub release](https://github.com/ryusui-hiro/document-svg/releases) after 2.4.0. It runs wherever Node.js 18 or newer runs and needs no compiler. It is slower than the native package and blocks the event loop while it converts, so run it in a worker thread on a server.

```bash
npm install https://github.com/ryusui-hiro/document-svg/releases/download/v<version>/docsvg-browser-<version>.tgz
```

```js
import { readFile } from 'node:fs/promises'
import { convertBytes } from 'document-svg-browser/node'

const report = await convertBytes('report.docx', await readFile('report.docx'))
console.log(report.pageCount, report.pages[0].svg.length)
```

- **Every format:** `cargo install document-svg --locked` builds the command, and `pip install document-svg` the Python package, on any system with Rust 1.89 or newer and a C compiler. Expect the build to take several minutes.
- **No build at all:** convert the files on a supported system and copy the SVG pages. They need nothing but a browser.

## Where the packages are published {#packages}

Every release is published to these pages at the same version. Open one to see the release history, the files for each platform and the install command.

| Package | Page | Install |
|---|---|---|
| Python (PyPI) | [pypi.org/project/document-svg](https://pypi.org/project/document-svg/) | `python -m pip install document-svg` |
| Node.js (npm) | [npmjs.com/package/document-svg](https://www.npmjs.com/package/document-svg) | `npm install document-svg` |
| Rust (crates.io) | [crates.io/crates/document-svg](https://crates.io/crates/document-svg) · [docs.rs](https://docs.rs/document-svg) | `cargo add document-svg` |
| CLI (GitHub Releases) | [github.com/ryusui-hiro/document-svg/releases](https://github.com/ryusui-hiro/document-svg/releases/latest) | `docsvg --version` |

## Command line {#cli}

### Download a ready-made file {#cli-release}

1. Open [GitHub Releases](https://github.com/ryusui-hiro/document-svg/releases/latest) and download the archive for your system:

| System | File |
|---|---|
| macOS, Apple silicon | `docsvg-<version>-aarch64-apple-darwin.zip` |
| macOS, Intel | `docsvg-<version>-x86_64-apple-darwin.zip` |
| Windows, x64 | `docsvg-<version>-x86_64-pc-windows-msvc.zip` |
| Windows, Arm64 | `docsvg-<version>-aarch64-pc-windows-msvc.zip` |
| Linux, x64 (any distribution) | `docsvg-<version>-x86_64-unknown-linux-musl.zip` |
| Linux, Arm64 (any distribution) | `docsvg-<version>-aarch64-unknown-linux-musl.zip` |

2. Check the download against `SHA256SUMS` from the same release:

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing
```

On Windows PowerShell, compare the output of `Get-FileHash docsvg-<version>-x86_64-pc-windows-msvc.zip` with the line in `SHA256SUMS`.

3. Unpack it and put `docsvg` (`docsvg.exe` on Windows) in a folder on your `PATH`, for example `~/.local/bin` or `C:\Users\<you>\bin`.

### Install with cargo {#cli-cargo}

If you have Rust, this builds and installs the command into `~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows):

```bash
cargo install document-svg --locked
```

`--locked` builds with the exact dependency versions the release was tested with.

### Check the command {#cli-check}

```bash
docsvg --version
```

```text
docsvg 2.1.0
```

`docsvg formats pdf` lists what the command knows about a format, and `docsvg --help` lists every option.

## Python {#python}

Create a virtual environment for your project first, so the package does not mix with other projects:

```bash
python -m venv .venv
source .venv/bin/activate        # Windows: .venv\Scripts\activate
```

Then install the package:

```bash
python -m pip install document-svg
```

With uv, `uv add document-svg` in a project or `uv pip install document-svg` in an environment does the same. The package is published as ready-made wheels for Windows, macOS and Linux (x64 and Arm64), so pip never compiles anything. One wheel covers every Python version from 3.10 on.

Check it:

```bash
python -c "import document_svg, importlib.metadata as m; print(m.version('document-svg'))"
```

```text
2.1.0
```

The package name on PyPI is `document-svg`; the module you import is `document_svg`.

## Node.js {#node}

```bash
npm install document-svg
```

pnpm (`pnpm add document-svg`), Yarn (`yarn add document-svg`) and Bun (`bun add document-svg`) work the same way. npm also installs one small native package for your system, such as `document-svg-darwin-arm64` or `document-svg-linux-x64-gnu`, and loads it automatically. Keep optional dependencies enabled (do not install with `--no-optional` or `--omit=optional`), or the native package is missing.

Check it:

```bash
node -e "const d = require('document-svg'); console.log(Object.keys(d))"
```

```text
[ 'convert', 'preview', 'reverse', 'transform', ... ]
```

`npm ls document-svg` shows the installed version. The package has type definitions, so TypeScript needs no `@types` package. In an ES module, write `import { preview } from 'document-svg'`.

### Electron {#electron}

> [!WARNING]
> Call document-svg from Electron's main process (or a utility process), never from a renderer. The native module is built for Node's ABI-stable N-API, so it needs no `electron-rebuild`. If you package with `asar`, unpack the native package: for example, in electron-builder set `asarUnpack: ["**/node_modules/document-svg-*/**"]`.

## Rust {#rust}

```bash
cargo add document-svg
```

That adds the library to your `Cargo.toml`. The command-line program is only built by `cargo install`; adding the crate does not add it to your project. The API documentation is on [docs.rs](https://docs.rs/document-svg).

## Browser {#browser}

The browser build converts PDF, Word, Excel and PowerPoint inside a web page with WebAssembly. It is not on npm: take `docsvg-browser-<version>.tgz` from a [GitHub release](https://github.com/ryusui-hiro/document-svg/releases) after 2.4.0 or build it from the repository, and serve the files with your site. See [Showing pages in a web page](web.md#wasm).

## AI assistants {#assistants}

| Assistant | Install |
|---|---|
| Claude Code | `/plugin marketplace add ryusui-hiro/document-svg`, then `/plugin install document-svg@document-svg` |
| Codex | `./scripts/install-codex-plugin.sh` in a checkout of the repository, then start a new task |
| GitHub Copilot coding agent | The `setup-docsvg` action in your Copilot setup steps ([CI and GitHub Actions](ci.md#copilot)) |
| GitHub CLI | `./scripts/install-gh-extension.sh`, then `gh docsvg convert report.pdf --output preview/report` |

The installers use the release download when Rust is not installed and check its checksum. Installing the Claude Code plugin from the marketplace does not install `docsvg` itself; run `/document-svg:setup` to check for it. The plugins also need Python 3.

### Connect an agent to `docsvg mcp` {#mcp}

`docsvg mcp` gives an agent tools to convert, read and check documents ([what they do](ai.md#assistants)). It needs docsvg 2.2 or later on the agent's machine.

| Agent | How |
|---|---|
| Claude Code | The plugin starts it for you. Without the plugin: `claude mcp add docsvg -- docsvg mcp` |
| Codex | `codex mcp add docsvg -- docsvg mcp` |
| GitHub Copilot in VS Code | Add `.vscode/mcp.json` with `{"servers": {"docsvg": {"type": "stdio", "command": "docsvg", "args": ["mcp"]}}}` |
| GitHub Copilot coding agent | Repository settings → Copilot → MCP configuration: `{"mcpServers": {"docsvg": {"type": "local", "command": "docsvg", "args": ["mcp"], "tools": ["*"]}}}`, with docsvg installed by your Copilot setup steps. Or use a custom agent such as this repository's [`.github/agents/document-svg.agent.md`](../../../.github/agents/document-svg.agent.md) |

The server works only inside the folder it starts in and the library. Add `--root DIR` (repeatable) to allow other folders, and `--library DIR` to use another library.

An app that calls the OpenAI Responses API cannot start a local MCP server; `docsvg mcp --transport responses` (function tools) and `--transport http` (Streamable HTTP on `127.0.0.1`) are for it, see [Responses API](responses-api.md).

## Install from source {#source}

Build from source when you want a change that is not released yet, or to work on document-svg itself.

```bash
git clone https://github.com/ryusui-hiro/document-svg.git
cd document-svg
cargo build --release
./target/release/docsvg --version
```

The `main` branch passes every test, but it can change between releases. Use a release for anything you depend on.

### Editable Python install {#python-dev}

To try a change to the Python package without publishing it, build the extension into a virtual environment with maturin:

```bash
python3 -m venv .venv
.venv/bin/python -m pip install maturin pytest
cd bindings/python
VIRTUAL_ENV=$PWD/../../.venv ../../.venv/bin/maturin develop
cd ../..
.venv/bin/python -m pytest bindings/python/tests
```

Run `maturin develop` again after changing Rust code. Running the tests without it fails with `No module named 'document_svg'`, which means the module was not built, not that the binding is broken.

### Node.js package from source {#node-dev}

```bash
cd bindings/node
npm ci
npm run build
npm test
```

`npm run build` writes the native module for your system next to `index.js`, and `require('./bindings/node')` loads it.

## Working offline {#offline}

document-svg never connects to the network: not to convert, not to check for updates, and not to load fonts or images that a document links to. Once installed it works the same with no connection. To install on a machine without internet access, download the release archive, the wheel (`document_svg-<version>-cp310-abi3-<platform>.whl`) or the npm tarballs (`document-svg-<version>.tgz` and the one for the target system) on another machine, copy them over, and install from the files:

```bash
python -m pip install ./document_svg-2.1.0-cp310-abi3-manylinux_2_28_x86_64.whl
npm install ./document-svg-2.1.0.tgz ./document-svg-linux-x64-gnu-2.1.0.tgz
```

## Check what you installed {#verify}

Every release is built by GitHub Actions from this repository and published from there without a stored password, and each registry keeps a signed record of that. These commands ask for that record, so they also notice a package that somebody else published under the name:

```bash
npm audit signatures                                             # in your project: npm packages
gh api repos/ryusui-hiro/document-svg/releases/latest --jq .tag_name   # the newest version there should be
sha256sum --check --ignore-missing SHA256SUMS                    # beside a file from GitHub Releases
```

| Where from | What to look for |
|---|---|
| npm | `npm audit signatures` counts the package under "verified attestations". Its page on npmjs.com names the repository `ryusui-hiro/document-svg` and the workflow `publish-npm.yml` under Provenance |
| PyPI | The file's details on pypi.org name the publisher `publish-pypi.yml` of the same repository |
| crates.io | The version page says it was published from the same repository. cargo compares the checksum itself |
| GitHub Releases | `SHA256SUMS` shows that a file arrived undamaged. It lies beside the files, so it does not show who made them |

The names are exactly `document-svg` and, on npm, eight packages for the systems it runs on: `document-svg-linux-x64-gnu`, `document-svg-linux-arm64-gnu`, `document-svg-linux-x64-musl`, `document-svg-linux-arm64-musl`, `document-svg-darwin-x64`, `document-svg-darwin-arm64`, `document-svg-win32-x64-msvc` and `document-svg-win32-arm64-msvc`. A package with another ending is not ours.

None of them runs anything while it is installed, so you can keep npm from running install scripts at all: `npm install --ignore-scripts document-svg`. In a project, commit the lock file and install with `npm ci`, `uv sync` or `cargo build --locked`, so that a new version only comes in when you ask for it.

What this proves is where a package comes from, not that it is free of mistakes. [Safety & limits](https://ryusui-hiro.github.io/document-svg/safety.html) says what it cannot promise.

## Upgrading {#upgrade}

| Package | Upgrade |
|---|---|
| Python | `python -m pip install --upgrade document-svg` |
| Node.js | `npm install document-svg@latest` |
| cargo | `cargo install document-svg --locked` again |
| Release download | Replace the file |

Read the [changelog](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md) first: it lists every change in output, option and API.

## Troubleshooting {#troubleshooting}

| What you see | What to do |
|---|---|
| `docsvg: command not found` | The folder you put `docsvg` in is not on `PATH`. Run it with its full path, or add the folder to `PATH` and open a new terminal. |
| macOS says the downloaded `docsvg` cannot be opened | Run `xattr -d com.apple.quarantine ./docsvg` once, after checking the checksum. |
| `No module named 'document_svg'` | The package is installed in another environment. Activate the right one, or run `python -m pip install document-svg` with the same `python` you use to run your code. |
| pip tries to build from source and fails | Your Python or platform has no ready-made wheel (for example Python 3.9, or an old Linux with glibc older than 2.28). Use Python 3.10 or newer on a [supported system](#platforms). On Alpine, use a release after 2.4.0 or a Debian-based image. |
| `Cannot find module 'document-svg-…'` in Node.js | The native package for your system was not installed, often because optional dependencies were left out or `node_modules` was copied from another system. Delete `node_modules` and run `npm install` on the target system. If it stays missing, the lockfile was written without it ([npm issue 4828](https://github.com/npm/cli/issues/4828)): delete `package-lock.json` too. Releases after 2.4.0 name the missing package and the command that adds it. |
| `The specified module could not be found` or `VCRUNTIME140.dll was not found` on Windows | Up to 2.4.0: install the Microsoft Visual C++ Redistributable, or use a later release ([Windows](#platforms)). |
| `no ready-made build for …` in Node.js | There is no native package for this system. See [Other systems](#platforms-none). |

## Pitfalls {#pitfalls}

> [!WARNING]
> **Keep npm's optional dependencies.** The native package for your system is one of them. Without it Node.js fails with `Cannot find module 'document-svg-…'`.

> [!WARNING]
> **The Python package and module names differ.** Install `document-svg`, import `document_svg`.

> [!WARNING]
> **`cargo add` does not install the command.** Only `cargo install document-svg --locked` builds `docsvg`.

> [!WARNING]
> **Check a download before you run it.** Compare it with `SHA256SUMS`, and only then remove the macOS quarantine flag.

> [!WARNING]
> **`main` is not a release.** It passes every test but can change between releases. Use a release for anything you depend on.

## Related pages {#related}

- [Quickstart](quickstart.md): Convert your first file in five minutes.
- [Command line](cli.md): The everyday commands and options.
- [Frequently asked questions](faq.md#version): How to tell which version you have.
- [Reference](https://ryusui-hiro.github.io/document-svg/reference.html): Every function, option and default.
