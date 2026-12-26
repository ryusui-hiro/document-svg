# 安装

根据你要调用 document-svg 的环境来安装它；每个包都包含完整的转换器。

下面的包只需要其中一个。除了从源码构建和 Rust crate 本身之外，任何包都不需要安装 Rust。

## 开始之前 {#before}

| 包 | 需要 | 测试平台 |
|---|---|---|
| 命令 `docsvg`（发布版下载） | 无 | Windows、macOS、Linux（x64 和 Arm64） |
| Python | Python 3.10 或更高版本 | Windows、macOS 11+、glibc 2.28+ 的 Linux（x64 和 Arm64） |
| Node.js | Node.js 18 或更高版本 | Windows、macOS、glibc 或 musl 的 Linux（x64 和 Arm64） |
| Rust crate | Rust 1.89 或更高版本（stable） | Rust 支持的任何平台 |

不需要其他任何东西：无需安装系统库、字体、Office 或浏览器，document-svg 在运行时也从不下载任何内容。

## 快速安装 {#quick}

选择你要调用它的环境。下面各节分别说明每种环境、如何检查安装结果，以及安装失败时怎么办。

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

### 命令行

```bash
cargo install document-svg --locked
```

没有 Rust 时，请改为下载现成文件，参见[下载现成文件](#cli-release)。
<!-- /tabs -->

## 软件包发布在哪里 {#packages}

每个版本都以相同的版本号发布到下面这些页面。打开页面可以看到版本历史、各平台的文件和安装命令。

| 软件包 | 页面 | 安装 |
|---|---|---|
| Python (PyPI) | [pypi.org/project/document-svg](https://pypi.org/project/document-svg/) | `python -m pip install document-svg` |
| Node.js (npm) | [npmjs.com/package/document-svg](https://www.npmjs.com/package/document-svg) | `npm install document-svg` |
| Rust (crates.io) | [crates.io/crates/document-svg](https://crates.io/crates/document-svg) · [docs.rs](https://docs.rs/document-svg) | `cargo add document-svg` |
| CLI (GitHub Releases) | [github.com/ryusui-hiro/document-svg/releases](https://github.com/ryusui-hiro/document-svg/releases/latest) | `docsvg --version` |

## 命令行 {#cli}

### 下载现成文件 {#cli-release}

1. 打开 [GitHub Releases](https://github.com/ryusui-hiro/document-svg/releases/latest)，下载适合你系统的压缩包：

| 系统 | 文件 |
|---|---|
| macOS，Apple silicon | `docsvg-<version>-aarch64-apple-darwin.zip` |
| macOS，Intel | `docsvg-<version>-x86_64-apple-darwin.zip` |
| Windows，x64 | `docsvg-<version>-x86_64-pc-windows-msvc.zip` |
| Windows，Arm64 | `docsvg-<version>-aarch64-pc-windows-msvc.zip` |
| Linux，x64（任何发行版） | `docsvg-<version>-x86_64-unknown-linux-musl.zip` |
| Linux，Arm64（任何发行版） | `docsvg-<version>-aarch64-unknown-linux-musl.zip` |

2. 用同一发布版中的 `SHA256SUMS` 校验下载的文件：

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing
```

在 Windows PowerShell 中，将 `Get-FileHash docsvg-<version>-x86_64-pc-windows-msvc.zip` 的输出与 `SHA256SUMS` 中对应的行进行比较。

3. 解压，然后把 `docsvg`（Windows 上为 `docsvg.exe`）放到 `PATH` 中的某个文件夹，例如 `~/.local/bin` 或 `C:\Users\<you>\bin`。

### 用 cargo 安装 {#cli-cargo}

如果你已安装 Rust，下面的命令会构建该命令并安装到 `~/.cargo/bin`（Windows 上为 `%USERPROFILE%\.cargo\bin`）：

```bash
cargo install document-svg --locked
```

`--locked` 使用该发布版测试时所用的确切依赖版本进行构建。

### 检查命令 {#cli-check}

```bash
docsvg --version
```

```text
docsvg 2.1.0
```

`docsvg formats pdf` 列出该命令对某种格式的支持信息，`docsvg --help` 列出所有选项。

## Python {#python}

先为项目创建一个虚拟环境，避免该包与其他项目混在一起：

```bash
python -m venv .venv
source .venv/bin/activate        # Windows: .venv\Scripts\activate
```

然后安装该包：

```bash
python -m pip install document-svg
```

使用 uv 时，在项目中运行 `uv add document-svg`，或在环境中运行 `uv pip install document-svg`，效果相同。该包以现成的 wheel 发布，覆盖 Windows、macOS 和 Linux（x64 和 Arm64），因此 pip 从不编译任何内容。一个 wheel 适用于 3.10 及以后的所有 Python 版本。

检查安装：

```bash
python -c "import document_svg, importlib.metadata as m; print(m.version('document-svg'))"
```

```text
2.1.0
```

PyPI 上的包名是 `document-svg`；导入的模块名是 `document_svg`。

## Node.js {#node}

```bash
npm install document-svg
```

pnpm（`pnpm add document-svg`）、Yarn（`yarn add document-svg`）和 Bun（`bun add document-svg`）的用法相同。npm 还会为你的系统安装一个小型原生包，例如 `document-svg-darwin-arm64` 或 `document-svg-linux-x64-gnu`，并自动加载它。请保持可选依赖处于启用状态（不要用 `--no-optional` 或 `--omit=optional` 安装），否则会缺少该原生包。

检查安装：

```bash
node -e "const d = require('document-svg'); console.log(Object.keys(d))"
```

```text
[ 'convert', 'preview', 'reverse', 'transform', ... ]
```

`npm ls document-svg` 显示已安装的版本。该包自带类型定义，因此 TypeScript 不需要 `@types` 包。在 ES 模块中，写 `import { preview } from 'document-svg'`。

### Electron {#electron}

> [!WARNING]
> 请在 Electron 的主进程（或 utility 进程）中调用 document-svg，不要在渲染进程中调用。原生模块基于 Node 的 ABI 稳定的 N-API 构建，因此不需要 `electron-rebuild`。如果使用 `asar` 打包，请解包该原生包：例如在 electron-builder 中设置 `asarUnpack: ["**/node_modules/document-svg-*/**"]`。

## Rust {#rust}

```bash
cargo add document-svg
```

这会把该库添加到你的 `Cargo.toml`。命令行程序只由 `cargo install` 构建；添加 crate 不会把它加入你的项目。API 文档位于 [docs.rs](https://docs.rs/document-svg)。

## 浏览器 {#browser}

浏览器版本使用 WebAssembly 在网页内转换 PDF、Word、Excel 和 PowerPoint。它不作为包发布：你需要从仓库构建它，并随网站一起提供这些文件。参见[在网页中显示页面](web.md#wasm)。

## AI 助手 {#assistants}

| 助手 | 安装 |
|---|---|
| Claude Code | `/plugin marketplace add ryusui-hiro/document-svg`，然后 `/plugin install document-svg@document-svg` |
| Codex | 在仓库的检出目录中运行 `./scripts/install-codex-plugin.sh`，然后开始一个新任务 |
| GitHub Copilot coding agent | 在 Copilot 设置步骤中使用 `setup-docsvg` action（[CI 与 GitHub Actions](ci.md#copilot)） |
| GitHub CLI | `./scripts/install-gh-extension.sh`，然后 `gh docsvg convert report.pdf --output preview/report` |

未安装 Rust 时，安装脚本会使用发布版下载，并校验其校验和。从插件市场安装 Claude Code 插件不会安装 `docsvg` 本身，请运行 `/document-svg:setup` 检查。插件还需要 Python 3。

### 把代理连接到 `docsvg mcp` {#mcp}

`docsvg mcp` 为代理提供转换、阅读和检查文档的工具（[功能](ai.md#assistants)）。代理所在的机器需要 docsvg 2.2 或更高版本。

| 代理 | 方法 |
|---|---|
| Claude Code | 插件会自动启动它。不使用插件时：`claude mcp add docsvg -- docsvg mcp` |
| Codex | `codex mcp add docsvg -- docsvg mcp` |
| VS Code 中的 GitHub Copilot | 添加 `.vscode/mcp.json`，内容为 `{"servers": {"docsvg": {"type": "stdio", "command": "docsvg", "args": ["mcp"]}}}` |
| GitHub Copilot 编码代理 | 在仓库 Settings → Copilot → MCP configuration 中填写 `{"mcpServers": {"docsvg": {"type": "local", "command": "docsvg", "args": ["mcp"], "tools": ["*"]}}}`，并在 Copilot 的设置步骤中安装 docsvg。也可以使用自定义代理，例如本仓库的 [`.github/agents/document-svg.agent.md`](../../../.github/agents/document-svg.agent.md) |

服务器只在启动时所在的文件夹和库中工作。要允许其他文件夹，加上 `--root DIR`（可重复）；要使用另一个库，加上 `--library DIR`。

调用 OpenAI Responses API 的应用无法启动本机的 MCP 服务器；`docsvg mcp --transport responses`（函数工具）和 `--transport http`（`127.0.0.1` 上的 Streamable HTTP）就是为此准备的，参见 [Responses API](responses-api.md)。

## 从源码安装 {#source}

当你需要尚未发布的改动，或要开发 document-svg 本身时，从源码构建。

```bash
git clone https://github.com/ryusui-hiro/document-svg.git
cd document-svg
cargo build --release
./target/release/docsvg --version
```

`main` 分支通过所有测试，但在两次发布之间可能发生变化。凡是你要依赖的场景，请使用发布版。

### 可编辑的 Python 安装 {#python-dev}

要在不发布的情况下试用 Python 包的改动，请用 maturin 把扩展构建到虚拟环境中：

```bash
python3 -m venv .venv
.venv/bin/python -m pip install maturin pytest
cd bindings/python
VIRTUAL_ENV=$PWD/../../.venv ../../.venv/bin/maturin develop
cd ../..
.venv/bin/python -m pytest bindings/python/tests
```

修改 Rust 代码后，请再次运行 `maturin develop`。不运行它就执行测试会失败并显示 `No module named 'document_svg'`，这表示模块尚未构建，而不是绑定有问题。

### 从源码构建 Node.js 包 {#node-dev}

```bash
cd bindings/node
npm ci
npm run build
npm test
```

`npm run build` 会在 `index.js` 旁边写出适合你系统的原生模块，`require('./bindings/node')` 会加载它。

## 离线使用 {#offline}

document-svg 从不连接网络：转换时不连接，不检查更新，也不加载文档所链接的字体或图像。安装后，在没有网络连接时也能同样工作。要在无法访问互联网的机器上安装，请在另一台机器上下载发布版压缩包、wheel（`document_svg-<version>-cp310-abi3-<platform>.whl`）或 npm tarball（`document-svg-<version>.tgz` 以及目标系统对应的那个），复制过去，然后从这些文件安装：

```bash
python -m pip install ./document_svg-2.1.0-cp310-abi3-manylinux_2_28_x86_64.whl
npm install ./document-svg-2.1.0.tgz ./document-svg-linux-x64-gnu-2.1.0.tgz
```

## 核实安装的内容 {#verify}

每个版本都由 GitHub Actions 从本仓库构建，并从那里发布，不保存任何密码；各个注册表都留有带签名的记录。下面的命令会核对这份记录，因此也能发现别人用同一名称发布的包：

```bash
npm audit signatures                                             # 在你的项目里：npm 包
gh api repos/ryusui-hiro/document-svg/releases/latest --jq .tag_name   # 应有的最新版本
sha256sum --check --ignore-missing SHA256SUMS                    # 在 GitHub Releases 下载的文件旁边
```

| 来源 | 看什么 |
|---|---|
| npm | `npm audit signatures` 把该包计入“verified attestations”。npmjs.com 页面的 Provenance 中写着仓库 `ryusui-hiro/document-svg` 和工作流 `publish-npm.yml` |
| PyPI | pypi.org 上文件的详细信息写明发布者是同一仓库的 `publish-pypi.yml` |
| crates.io | 版本页面写明从同一仓库发布。校验和由 cargo 自行比对 |
| GitHub Releases | `SHA256SUMS` 说明文件完整无损。它与文件放在一起，因此不能说明是谁制作的 |

名称只有 `document-svg`，以及 npm 上对应各运行环境的八个包：`document-svg-linux-x64-gnu`、`document-svg-linux-arm64-gnu`、`document-svg-linux-x64-musl`、`document-svg-linux-arm64-musl`、`document-svg-darwin-x64`、`document-svg-darwin-arm64`、`document-svg-win32-x64-msvc` 和 `document-svg-win32-arm64-msvc`。后缀不在其中的包不是本项目的。

这些包在安装过程中都不运行任何东西，所以可以完全禁止 npm 的安装脚本：`npm install --ignore-scripts document-svg`。在项目中请提交锁文件，并用 `npm ci`、`uv sync` 或 `cargo build --locked` 安装，这样只有你主动升级时才会引入新版本。

这些能证明包的来源，不能证明其中没有错误。无法保证的事见[安全与局限](https://ryusui-hiro.github.io/document-svg/safety.html)。

## 升级 {#upgrade}

| 包 | 升级 |
|---|---|
| Python | `python -m pip install --upgrade document-svg` |
| Node.js | `npm install document-svg@latest` |
| cargo | 再次运行 `cargo install document-svg --locked` |
| 发布版下载 | 替换该文件 |

请先阅读[更新日志](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md)：其中列出了输出、选项和 API 的每一项改动。

## 故障排查 {#troubleshooting}

| 你看到的现象 | 处理方法 |
|---|---|
| `docsvg: command not found` | 放置 `docsvg` 的文件夹不在 `PATH` 中。用完整路径运行它，或把该文件夹加入 `PATH` 并打开一个新终端。 |
| macOS 提示无法打开下载的 `docsvg` | 校验校验和之后，运行一次 `xattr -d com.apple.quarantine ./docsvg`。 |
| `No module named 'document_svg'` | 该包安装在另一个环境中。激活正确的环境，或用运行代码时所用的同一个 `python` 执行 `python -m pip install document-svg`。 |
| pip 尝试从源码构建并失败 | 你的 Python 或平台没有现成的 wheel（例如 Python 3.9，或 glibc 低于 2.28 的旧版 Linux）。请在受支持的系统上使用 Python 3.10 或更高版本。 |
| Node.js 中出现 `Cannot find module 'document-svg-…'` | 没有安装适合你系统的原生包，通常是因为省略了可选依赖，或 `node_modules` 是从另一个系统复制过来的。删除 `node_modules`，然后在目标系统上运行 `npm install`。 |

## 注意事项 {#pitfalls}

> [!WARNING]
> **保留 npm 的可选依赖。** 适合你系统的原生包就是其中之一。没有它，Node.js 会因 `Cannot find module 'document-svg-…'` 而失败。

> [!WARNING]
> **Python 的包名和模块名不同。** 安装的是 `document-svg`，导入的是 `document_svg`。

> [!WARNING]
> **`cargo add` 不会安装命令。** 只有 `cargo install document-svg --locked` 会构建 `docsvg`。

> [!WARNING]
> **运行下载的文件之前先检查它。** 将其与 `SHA256SUMS` 比对，之后再去掉 macOS 的隔离标记。

> [!WARNING]
> **`main` 不是发布版。** 它通过了所有测试，但在两个发布版之间可能变化。凡是你要依赖的场合，请使用发布版。

## 相关页面 {#related}

- [快速入门](quickstart.md): 用五分钟转换第一个文件。
- [命令行](cli.md): 日常命令和选项。
- [常见问题](faq.md#version): 如何知道你使用的是哪个版本。
- [参考](https://ryusui-hiro.github.io/document-svg/reference.html): 所有函数、选项和默认值。
