# インストール

document-svg は呼び出す場所に合わせてインストールします。どのパッケージにも変換器全体が入っています。

必要なのは下のパッケージのうち 1 つだけです。ソースからビルドする場合と Rust クレートを使う場合を除き、Rust のインストールは不要です。

## 始める前に {#before}

| パッケージ | 必要なもの | 動作確認済みの環境 |
|---|---|---|
| `docsvg` コマンド（リリース版のダウンロード） | なし | Windows、macOS、Linux（x64 と Arm64） |
| Python | Python 3.10 以降 | Windows、macOS 11 以降、glibc 2.28 以降の Linux（x64 と Arm64） |
| Node.js | Node.js 18 以降 | Windows、macOS、glibc または musl の Linux（x64 と Arm64） |
| Rust クレート | Rust 1.89 以降（stable） | Rust が対応するすべてのプラットフォーム |

版の下限、古い環境、対応していない環境での方法は[ビルド済みで使える環境](#platforms)にあります。ほかには何も要りません。システムライブラリ、フォント、Office、ブラウザのインストールは不要で、document-svg は実行中に何もダウンロードしません。

## すぐにインストール {#quick}

呼び出す場所を選んでください。それぞれの確認方法と、うまくいかないときの対処は、下の各節で説明します。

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

### コマンドライン

```bash
cargo install document-svg --locked
```

Rust がない場合は、[ビルド済みファイルをダウンロードする](#cli-release)のとおり、代わりにビルド済みのファイルをダウンロードしてください。
<!-- /tabs -->

## ビルド済みで使える環境 {#platforms}

次の環境では何もコンパイルせず、Rust も要りません。どの行も x64 と Arm64 の両方にあてはまります。

| 環境 | Node.js パッケージ | Python パッケージ | コマンド |
|---|---|---|---|
| Windows | 10、Server 2016 以降 | 10、Server 2016 以降 | 10、Server 2016 以降 |
| macOS（Apple シリコンと Intel） | 11 以降 | 11 以降 | 11 以降 |
| glibc の Linux（Ubuntu、Debian、RHEL、Amazon Linux） | glibc 2.17 以降 | glibc 2.28 以降 | 版を問わない |
| musl の Linux（Alpine） | musl 1.2 | musl 1.2（2.4.0 より後のリリース） | 版を問わない |

Node.js と Python にもそれぞれ必要な環境があり、多くの場合そちらのほうが厳しくなります。たとえば公式の Node.js 18 以降には glibc 2.28 が必要です。

> [!NOTE]
> 2.4.0 までは、Windows で Node.js パッケージとコマンドを使うのに Microsoft Visual C++ 再頒布可能パッケージ（2015 以降）が必要です。多くの PC には入っていますが、Windows コンテナーや入れたばかりの Windows には入っておらず、`The specified module could not be found` や `VCRUNTIME140.dll was not found` と表示されます。それより後のリリースでは不要です。

### 自分の環境を確かめる {#platforms-check}

```bash
node -p "process.platform + ' ' + process.arch"   # "linux x64" など
python -c "import platform; print(platform.platform())"
ldd --version                                      # Linux: glibc とその版、または musl
```

そのうえで、手元のコンピューターだけでなく、実際に動かす環境でもインストールしてファイルを 1 つ変換してください。2.4.0 より後のリリースは、公開する前に同じ方法で確かめています。表の各環境で npm と pip からインストールし（Linux は上の表でいちばん古いイメージも含みます）、PDF、Word、Excel、PowerPoint、draw.io、DXF を変換します。公開したパッケージも、毎週インストールして動かし直しています。

### 別の環境向けにインストールする {#platforms-other}

npm と pip は、実行しているコンピューター向けのビルドを選びます。Mac で Linux の関数を用意するときのように、動かす環境が違う場合は対象を指定します。

```bash
npm install --os=linux --cpu=arm64 --libc=musl document-svg      # Alpine 向け。ほかの Linux は glibc
python -m pip install --platform manylinux_2_28_aarch64 --only-binary=:all: --target package document-svg
```

pnpm と Yarn には `supportedArchitectures` という設定があります。Docker では、イメージの中でインストールし、`node_modules` をビルドコンテキストに入れないでください（[Docker のレシピ](recipe-docker.md)）。

### それ以外の環境 {#platforms-none}

32 ビットの環境（32 ビット版 Raspberry Pi OS、Windows の 32 ビット版 Node.js）、FreeBSD、Android、RISC-V、ブラウザの中の Node.js（StackBlitz）向けのビルド済みパッケージはありません。代わりに次の方法が使えます。

- **Node.js で PDF、Word、Excel、PowerPoint を変換する:** WebAssembly 版のパッケージを使います。2.4.0 より後の各 [GitHub Release](https://github.com/ryusui-hiro/document-svg/releases) にファイルとして付いています。Node.js 18 以降が動く環境ならどこでも動き、コンパイラーは要りません。ネイティブ版より遅く、変換中はイベントループを止めるので、サーバーではワーカースレッドで動かしてください。

```bash
npm install https://github.com/ryusui-hiro/document-svg/releases/download/v<version>/docsvg-browser-<version>.tgz
```

```js
import { readFile } from 'node:fs/promises'
import { convertBytes } from 'document-svg-browser/node'

const report = await convertBytes('report.docx', await readFile('report.docx'))
console.log(report.pageCount, report.pages[0].svg.length)
```

- **すべての形式を変換する:** Rust 1.89 以降と C コンパイラーがある環境なら、`cargo install document-svg --locked` でコマンドを、`pip install document-svg` で Python パッケージをビルドできます。ビルドには数分以上かかります。
- **何もビルドしない:** 対応している環境で変換し、できた SVG ページをコピーします。表示に必要なのはブラウザだけです。

## パッケージの公開先 {#packages}

どのリリースも、同じバージョン番号で次のページに公開しています。リリースの履歴や、OSごとのファイル、インストールのコマンドはここで確かめられます。

| パッケージ | ページ | インストール |
|---|---|---|
| Python (PyPI) | [pypi.org/project/document-svg](https://pypi.org/project/document-svg/) | `python -m pip install document-svg` |
| Node.js (npm) | [npmjs.com/package/document-svg](https://www.npmjs.com/package/document-svg) | `npm install document-svg` |
| Rust (crates.io) | [crates.io/crates/document-svg](https://crates.io/crates/document-svg) · [docs.rs](https://docs.rs/document-svg) | `cargo add document-svg` |
| CLI (GitHub Releases) | [github.com/ryusui-hiro/document-svg/releases](https://github.com/ryusui-hiro/document-svg/releases/latest) | `docsvg --version` |

## コマンドライン {#cli}

### ビルド済みファイルをダウンロードする {#cli-release}

1. [GitHub Releases](https://github.com/ryusui-hiro/document-svg/releases/latest) を開き、使っているシステム向けのアーカイブをダウンロードします。

| システム | ファイル |
|---|---|
| macOS、Apple シリコン | `docsvg-<version>-aarch64-apple-darwin.zip` |
| macOS、Intel | `docsvg-<version>-x86_64-apple-darwin.zip` |
| Windows、x64 | `docsvg-<version>-x86_64-pc-windows-msvc.zip` |
| Windows、Arm64 | `docsvg-<version>-aarch64-pc-windows-msvc.zip` |
| Linux、x64（ディストリビューションを問わない） | `docsvg-<version>-x86_64-unknown-linux-musl.zip` |
| Linux、Arm64（ディストリビューションを問わない） | `docsvg-<version>-aarch64-unknown-linux-musl.zip` |

2. 同じリリースの `SHA256SUMS` でダウンロードしたファイルを検証します。

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing
```

Windows PowerShell では、`Get-FileHash docsvg-<version>-x86_64-pc-windows-msvc.zip` の出力を `SHA256SUMS` の該当行と比べます。

3. アーカイブを展開し、`docsvg`（Windows では `docsvg.exe`）を `PATH` の通ったフォルダに置きます。たとえば `~/.local/bin` や `C:\Users\<you>\bin` です。

### cargo でインストールする {#cli-cargo}

Rust がある場合は、次のコマンドでビルドし、`~/.cargo/bin`（Windows では `%USERPROFILE%\.cargo\bin`）にインストールします。

```bash
cargo install document-svg --locked
```

`--locked` を付けると、リリース時にテストしたものと同じ依存関係のバージョンでビルドします。

### コマンドを確認する {#cli-check}

```bash
docsvg --version
```

```text
docsvg 2.1.0
```

`docsvg formats pdf` で、そのフォーマットについてコマンドが持っている情報を一覧できます。`docsvg --help` ではすべてのオプションを一覧できます。

## Python {#python}

先にプロジェクト用の仮想環境を作ります。こうするとパッケージがほかのプロジェクトと混ざりません。

```bash
python -m venv .venv
source .venv/bin/activate        # Windows: .venv\Scripts\activate
```

続けてパッケージをインストールします。

```bash
python -m pip install document-svg
```

uv を使う場合は、プロジェクトでは `uv add document-svg`、環境では `uv pip install document-svg` で同じことができます。パッケージは Windows、macOS、Linux（x64 と Arm64）向けのビルド済み wheel として公開しているので、pip がコンパイルすることはありません。1 つの wheel で Python 3.10 以降のすべてのバージョンに対応します。

確認します。

```bash
python -c "import document_svg, importlib.metadata as m; print(m.version('document-svg'))"
```

```text
2.1.0
```

PyPI でのパッケージ名は `document-svg`、import するモジュール名は `document_svg` です。

## Node.js {#node}

```bash
npm install document-svg
```

pnpm（`pnpm add document-svg`）、Yarn（`yarn add document-svg`）、Bun（`bun add document-svg`）でも同じように動きます。npm は、`document-svg-darwin-arm64` や `document-svg-linux-x64-gnu` のような、使っているシステム向けの小さなネイティブパッケージも 1 つインストールし、自動で読み込みます。optional dependencies は有効のままにしてください（`--no-optional` や `--omit=optional` を付けてインストールしないでください）。無効にするとネイティブパッケージが入りません。

確認します。

```bash
node -e "const d = require('document-svg'); console.log(Object.keys(d))"
```

```text
[ 'convert', 'preview', 'reverse', 'transform', ... ]
```

インストールされたバージョンは `npm ls document-svg` で確認できます。パッケージに型定義が含まれているので、TypeScript 用の `@types` パッケージは不要です。ES モジュールでは `import { preview } from 'document-svg'` と書きます。

### Electron {#electron}

> [!WARNING]
> document-svg は Electron のメインプロセス（またはユーティリティプロセス）から呼び出してください。レンダラーからは呼び出さないでください。ネイティブモジュールは Node の ABI 安定な N-API 向けにビルドしているので、`electron-rebuild` は不要です。`asar` でパッケージングする場合は、ネイティブパッケージを展開対象にします。たとえば electron-builder では `asarUnpack: ["**/node_modules/document-svg-*/**"]` を設定します。

## Rust {#rust}

```bash
cargo add document-svg
```

これでライブラリが `Cargo.toml` に追加されます。コマンドラインプログラムは `cargo install` でのみビルドされます。クレートを追加しても、プロジェクトにコマンドは入りません。API ドキュメントは [docs.rs](https://docs.rs/document-svg) にあります。

## ブラウザ {#browser}

ブラウザ版は、WebAssembly を使って PDF、Word、Excel、PowerPoint を Web ページの中で変換します。npm では公開していません。2.4.0 より後の [GitHub Release](https://github.com/ryusui-hiro/document-svg/releases) にある `docsvg-browser-<version>.tgz` を使うか、リポジトリからビルドし、サイトと一緒にファイルを配信します。[Web ページにページを表示する](web.md#wasm)を参照してください。

## AI アシスタント {#assistants}

| アシスタント | インストール |
|---|---|
| Claude Code | `/plugin marketplace add ryusui-hiro/document-svg` を実行し、続けて `/plugin install document-svg@document-svg` |
| Codex | リポジトリのチェックアウトで `./scripts/install-codex-plugin.sh` を実行し、新しいタスクを開始 |
| GitHub Copilot coding agent | Copilot のセットアップ手順で `setup-docsvg` アクションを使う（[CI と GitHub Actions](ci.md#copilot)） |
| GitHub CLI | `./scripts/install-gh-extension.sh` を実行し、続けて `gh docsvg convert report.pdf --output preview/report` |

インストーラーは、Rust がインストールされていなければリリース版をダウンロードして使い、そのチェックサムを検証します。Claude Code のプラグインをマーケットプレイスから入れた場合、`docsvg` 本体は入りません。`/document-svg:setup` で確認してください。プラグインには Python 3 も必要です。

### エージェントを `docsvg mcp` に接続する {#mcp}

`docsvg mcp` は、文書を変換し、読み、確認するツールをエージェントに渡します（[できること](ai.md#assistants)）。エージェントが動くマシンに docsvg 2.2 以降が必要です。

| エージェント | 方法 |
|---|---|
| Claude Code | プラグインが自動で起動します。プラグインなしなら `claude mcp add docsvg -- docsvg mcp` |
| Codex | `codex mcp add docsvg -- docsvg mcp` |
| VS Code の GitHub Copilot | `.vscode/mcp.json` に `{"servers": {"docsvg": {"type": "stdio", "command": "docsvg", "args": ["mcp"]}}}` を書く |
| GitHub Copilot コーディングエージェント | リポジトリの Settings → Copilot → MCP configuration に `{"mcpServers": {"docsvg": {"type": "local", "command": "docsvg", "args": ["mcp"], "tools": ["*"]}}}` を書き、Copilot のセットアップ手順で docsvg を入れる。またはこのリポジトリの [`.github/agents/document-svg.agent.md`](../../../.github/agents/document-svg.agent.md) のようなカスタムエージェントを使う |

サーバーが使うのは、起動したフォルダーとライブラリの中だけです。ほかのフォルダーを許すには `--root DIR`（繰り返し可）を、別のライブラリを使うには `--library DIR` を付けます。

OpenAI Responses API を呼ぶアプリは手元の MCP サーバーを起動できません。そのためには `docsvg mcp --transport responses`（関数ツール）と `--transport http`（`127.0.0.1` の Streamable HTTP）があります。[Responses API](responses-api.md) を見てください。

## ソースからインストールする {#source}

まだリリースされていない変更を使いたいときや、document-svg 自体を開発するときは、ソースからビルドします。

```bash
git clone https://github.com/ryusui-hiro/document-svg.git
cd document-svg
cargo build --release
./target/release/docsvg --version
```

`main` ブランチはすべてのテストに通っていますが、リリースの合間に変わることがあります。依存する用途にはリリース版を使ってください。

### Python の編集可能インストール {#python-dev}

Python パッケージへの変更を公開せずに試すには、maturin で拡張モジュールを仮想環境にビルドします。

```bash
python3 -m venv .venv
.venv/bin/python -m pip install maturin pytest
cd bindings/python
VIRTUAL_ENV=$PWD/../../.venv ../../.venv/bin/maturin develop
cd ../..
.venv/bin/python -m pytest bindings/python/tests
```

Rust のコードを変更したら、もう一度 `maturin develop` を実行します。これを実行せずにテストすると `No module named 'document_svg'` で失敗します。これはモジュールがビルドされていないという意味で、バインディングが壊れているわけではありません。

### ソースから Node.js パッケージをビルドする {#node-dev}

```bash
cd bindings/node
npm ci
npm run build
npm test
```

`npm run build` は、使っているシステム向けのネイティブモジュールを `index.js` の隣に書き出します。`require('./bindings/node')` で読み込めます。

## オフラインで使う {#offline}

document-svg はネットワークに接続しません。変換するときも、更新を確認するときも、文書がリンクしているフォントや画像を読み込むときも同じです。インストール後は、接続がなくても同じように動きます。インターネットにつながっていないマシンにインストールするには、別のマシンでリリースアーカイブ、wheel（`document_svg-<version>-cp310-abi3-<platform>.whl`）、または npm の tarball（`document-svg-<version>.tgz` と対象システム向けのもの）をダウンロードし、コピーしてからファイルを指定してインストールします。

```bash
python -m pip install ./document_svg-2.1.0-cp310-abi3-manylinux_2_28_x86_64.whl
npm install ./document-svg-2.1.0.tgz ./document-svg-linux-x64-gnu-2.1.0.tgz
```

## 入手したものを確かめる {#verify}

どのリリースも、GitHub Actions がこのリポジトリから作り、パスワードを保存せずにそこから公開します。その署名つきの記録が、公開先ごとに残ります。次のコマンドはその記録を確かめるので、別の人が同じ名前で公開したものにも気づけます。

```bash
npm audit signatures                                             # プロジェクトの中で：npm パッケージ
gh api repos/ryusui-hiro/document-svg/releases/latest --jq .tag_name   # あるはずの最新の版
sha256sum --check --ignore-missing SHA256SUMS                    # GitHub Releases のファイルの隣で
```

| 入手先 | 見る所 |
|---|---|
| npm | `npm audit signatures` の「verified attestations」に数えられること。npmjs.com のページの Provenance に、リポジトリ `ryusui-hiro/document-svg` とワークフロー `publish-npm.yml` が出ること |
| PyPI | pypi.org のファイルの詳細に、同じリポジトリの `publish-pypi.yml` が公開元として出ること |
| crates.io | 版のページに、同じリポジトリから公開したと出ること。チェックサムは cargo が自分で比べます |
| GitHub Releases | `SHA256SUMS` で、ファイルが壊れずに届いたことが分かります。ファイルと同じ場所にあるので、だれが作ったかまでは分かりません |

名前は `document-svg` と、npm では動く環境ごとの8つだけです：`document-svg-linux-x64-gnu`、`document-svg-linux-arm64-gnu`、`document-svg-linux-x64-musl`、`document-svg-linux-arm64-musl`、`document-svg-darwin-x64`、`document-svg-darwin-arm64`、`document-svg-win32-x64-msvc`、`document-svg-win32-arm64-msvc`。末尾がこれ以外のパッケージは、このプロジェクトのものではありません。

どのパッケージも、インストール中には何も実行しません。そのため、npm のインストールスクリプトを止めたままで使えます：`npm install --ignore-scripts document-svg`。プロジェクトではロックファイルをコミットし、`npm ci`、`uv sync`、`cargo build --locked` で入れてください。新しい版は、自分で上げたときにだけ入ります。

これで分かるのは、パッケージがどこから来たかです。誤りがないことの証明ではありません。約束できないことは、[安全性と限界](https://ryusui-hiro.github.io/document-svg/safety.html)にあります。

## アップグレード {#upgrade}

| パッケージ | アップグレード方法 |
|---|---|
| Python | `python -m pip install --upgrade document-svg` |
| Node.js | `npm install document-svg@latest` |
| cargo | もう一度 `cargo install document-svg --locked` |
| リリース版のダウンロード | ファイルを置き換える |

先に [変更履歴](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md) を読んでください。出力、オプション、API の変更がすべて載っています。

## うまくいかないとき {#troubleshooting}

| 起きていること | 対処 |
|---|---|
| `docsvg: command not found` | `docsvg` を置いたフォルダが `PATH` に入っていません。フルパスで実行するか、フォルダを `PATH` に追加して新しいターミナルを開いてください。 |
| macOS で、ダウンロードした `docsvg` を開けないと表示される | チェックサムを確認したうえで、`xattr -d com.apple.quarantine ./docsvg` を一度実行してください。 |
| `No module named 'document_svg'` | パッケージが別の環境にインストールされています。正しい環境を有効にするか、コードを実行するのと同じ `python` で `python -m pip install document-svg` を実行してください。 |
| pip がソースからビルドしようとして失敗する | 使っている Python またはプラットフォーム向けのビルド済み wheel がありません（たとえば Python 3.9 や、glibc が 2.28 より古い Linux）。[対応環境](#platforms)で Python 3.10 以降を使ってください。Alpine では、2.4.0 より後のリリースか Debian ベースのイメージを使ってください。 |
| Node.js で `Cannot find module 'document-svg-…'` | 使っているシステム向けのネイティブパッケージがインストールされていません。optional dependencies を省いた場合や、`node_modules` を別のシステムからコピーした場合によく起きます。`node_modules` を削除し、対象システムで `npm install` を実行してください。それでも入らないときは、lockfile にそのパッケージが書かれていません（[npm の issue 4828](https://github.com/npm/cli/issues/4828)）。`package-lock.json` も削除してください。2.4.0 より後のリリースでは、足りないパッケージの名前と、それを入れるコマンドがエラーに表示されます。 |
| Windows で `The specified module could not be found` または `VCRUNTIME140.dll was not found` | 2.4.0 までの場合は、Microsoft Visual C++ 再頒布可能パッケージを入れるか、それより後のリリースを使ってください（[Windows](#platforms)）。 |
| Node.js で `no ready-made build for …` | この環境向けのネイティブパッケージはありません。[それ以外の環境](#platforms-none)を見てください。 |

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **npm の optional dependencies を省かない。** 使っているシステム向けのネイティブパッケージはその 1 つです。これがないと、Node.js は `Cannot find module 'document-svg-…'` で失敗します。

> [!WARNING]
> **Python のパッケージ名とモジュール名は違う。** インストールするのは `document-svg`、import するのは `document_svg` です。

> [!WARNING]
> **`cargo add` ではコマンドはインストールされない。** `docsvg` をビルドするのは `cargo install document-svg --locked` だけです。

> [!WARNING]
> **ダウンロードしたファイルは実行する前に検証する。** `SHA256SUMS` と照合し、そのあとで初めて macOS の quarantine フラグを外してください。

> [!WARNING]
> **`main` はリリースではない。** すべてのテストに通っていますが、リリースの合間に変わることがあります。依存する用途にはリリース版を使ってください。

## 関連ページ {#related}

- [クイックスタート](quickstart.md): 5 分で最初のファイルを変換します。
- [コマンドライン](cli.md): 日常的に使うコマンドとオプション。
- [よくある質問](faq.md#version): 使っているバージョンを確かめる方法。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): すべての関数、オプション、デフォルト値。
