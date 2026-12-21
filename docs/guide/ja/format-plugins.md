# 形式プラグイン

形式プラグインは、このリポジトリの外にあるファイル形式を `docsvg` に教えるものです。形式の名前と、それを読むコマンドを書いたマニフェスト付きのフォルダです。`docsvg` はフォルダを見つけて形式を登録し、その形式のファイルを変換するときにコマンドを実行します。

社内だけの形式や、ライセンスの都合でこのリポジトリに入れられない形式に使います。プラグインは**不安定な機能**です。cargo の feature `format-plugins` を付けてビルドした `docsvg` が必要で、配布しているバイナリやパッケージには入っていません。マニフェストとコマンドとのやりとりは、安定と宣言するまでに変わることがあります。

> [!WARNING]
> **プラグインのコマンドは、あなたの権限でそのまま動きます。サンドボックスはありません。** プラグインを読み込むことは、他人のプログラムを自分のファイルに対して実行することです。信頼できるプラグインだけを読み込み、先にマニフェストを読んでください。実行されるプログラムの名前が書いてあります。

## はじめる前に {#before}

- feature 付きでビルドした `docsvg`：`cargo build --release --features format-plugins --bin docsvg`。付けずにビルドしたものには `--plugin-dir` がなく、プラグインの設定も読みません。
- プラグインのコマンドが必要とするもの。サンプルのプラグインには Python 3 が要ります。
- コマンドではなく Rust のコードで形式を登録する場合は、[リポジトリの外に置く場合](contributing-format.md#external)を見てください。

## サンプルのプラグインを試す {#quick}

リポジトリの `examples/plugins/points-format/` に小さなプラグインがあります。`x y` の組が並んだテキストファイルを読み、1 組を 1 つの点として描きます。

```bash
cargo build --release --features format-plugins --bin docsvg
printf '20 20\n100 80\n180 150\n' > demo.points
target/release/docsvg demo.points --output demo-out --plugin-dir examples/plugins/points-format
```

```text
converted Points 1 page(s) to demo-out in 41 ms
```

`demo-out/` には、ほかの形式と同じように `page-0001.svg` と `conversion.json` ができます。レポートの `source_format` は `points-format:points`（プラグイン名、コロン、形式の ID）です。

## プラグインのフォルダ {#folder}

```text
points-format/
├── .docsvg-plugin/
│   └── plugin.json
└── convert.py
```

マニフェストは `.docsvg-plugin/plugin.json` で、`.docsvg-plugin/` にはこれだけを置きます。コマンドのスクリプトやバイナリなど、ほかのものはプラグインのフォルダの直下に置きます。

```json
{
  "name": "points-format",
  "version": "0.1.0",
  "description": "Draws a text file of `x y` pairs as dots.",
  "formats": [
    {
      "id": "points",
      "name": "Points",
      "extensions": ["points"],
      "command": "python3",
      "args": ["${DOCSVG_PLUGIN_ROOT}/convert.py", "${DOCSVG_INPUT}"],
      "timeoutSeconds": 30
    }
  ]
}
```

| キー | 必須 | 内容 |
|---|---|---|
| `name` | 必須 | プラグイン名。小文字の英数字とハイフン。形式の ID の前に付き（`points-format:points`）、設定ファイルで有効にするときの名前でもあります。 |
| `version`、`description` | 任意 | `docsvg formats` とエラーメッセージに出ます。 |
| `formats[].id` | 必須 | プラグインの中での形式の ID。小文字の英数字とハイフン。 |
| `formats[].name` | 必須 | 人が見る名前。レポート、`data-source-format`、メッセージに出ます。 |
| `formats[].extensions` | 必須 | ドットなしの拡張子。空のリストにすると、`--format` でだけ指定できる形式になります。 |
| `formats[].command` | 必須 | 実行するプログラム。`./bin/read` はプラグインのフォルダの中のパスです（フォルダの外へ出るパスは断ります）。それ以外は `PATH` から探すプログラムです。シェルは通しません。 |
| `formats[].args` | 任意 | 引数。`${DOCSVG_PLUGIN_ROOT}` と `${DOCSVG_INPUT}` を置きかえます。どの引数にも `${DOCSVG_INPUT}` がなければ、入力のパスを最後の引数に足します。 |
| `formats[].timeoutSeconds` | 任意 | コマンドを実行できる秒数。1〜600、省略すると 60。 |

`docsvg` が知らないキーは無視するので、新しい版向けに書いたマニフェストも読み込めます。

## コマンドがすること {#command}

`docsvg` はコマンドを直接、プラグインのフォルダで、標準入力を閉じた状態で起動し、終わるのを待ちます。

| 受け取るもの | |
|---|---|
| 引数 | マニフェストに書いたとおり。`${DOCSVG_INPUT}` は入力の絶対パスになります。 |
| `DOCSVG_PLUGIN_ROOT` | プラグインのフォルダの絶対パス。 |
| `DOCSVG_INPUT` | 入力ファイルの絶対パス。コマンドが自分で読みます。 |
| `DOCSVG_PROTOCOL` | `1`。 |
| `DOCSVG_MAX_PAGES` | この実行のページ数の上限（`--max-pages`）。 |
| `DOCSVG_MAX_OUTPUT_BYTES` | 標準出力に書いてよいバイト数。 |

標準出力に JSON オブジェクトを 1 つ書き、終了コード 0 で終わることで答えます。

```json
{
  "protocol": 1,
  "pages": [
    { "svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\">…</svg>" }
  ],
  "warnings": ["line 4 is not an `x y` pair"]
}
```

- `protocol` は `1` でなければなりません。
- `pages` は、ページごとに SVG 文書を 1 つ、順番に入れます。
- `warnings` は任意です。読み込みが省いたものや読めなかったものを書くと、レポートに入ります。

失敗を伝えるには、理由を標準エラーに書いて、0 以外の終了コードで終わります。`docsvg` は変換を失敗にし、書かれた内容の先頭 2,000 文字を表示します。

各ページは、書き出す前に `.svg` の入力と同じ読み込みを通ります。そのため同じ規則がかかります。スクリプトなどの動く内容は断られ、その読み込みが描かないものは描かれません。プラグインの忠実度は `docsvg drawing.svg` と同じで、そのまま通すわけではありません。ページモデルの全部が必要な読み込みは、Rust で書きます（[リポジトリの外に置く場合](contributing-format.md#external)）。

## プラグインを読み込む {#load}

頼まないかぎり何も読み込まれません。頼み方は 3 つあります。

**その実行だけ：`--plugin-dir`。** プラグインのフォルダか、直下のサブフォルダがプラグインになっているフォルダを渡します。複数あればフラグを繰り返します。

```bash
docsvg demo.points --output out --plugin-dir ./points-format
docsvg demo.points --output out --plugin-dir ./all-my-plugins
```

**毎回：自分の設定ファイル。** プラグインを設定フォルダの `plugins/<名前>/` に置き、同じフォルダの `settings.json` で名前を書いて有効にします。

```json
{
  "enabledPlugins": { "points-format": true },
  "trustedProjects": ["/home/me/work/site-a"]
}
```

設定フォルダは、`$DOCSVG_CONFIG_DIR` があればそれ、なければ `$XDG_CONFIG_HOME/docsvg`、なければ `~/.config/docsvg`（Windows は `%APPDATA%\docsvg`）です。`plugins/` に置いてあるだけのプラグインは読み込まれません。`"名前": false` で無効にできます。

**プロジェクトごと：`.docsvg/settings.json`。** プロジェクトは、`docsvg` を実行するフォルダの `.docsvg/plugins/<名前>/` にプラグインを持ち、`.docsvg/settings.json` で有効にできます。このファイルは、**自分の設定ファイルの `trustedProjects` にそのプロジェクトのフォルダが書かれているときだけ**読まれます。リポジトリを clone してその中で `docsvg` を実行しただけで、リポジトリのコマンドが動くことはありません。信頼されていないプロジェクトの設定は読み飛ばされ、そのことが標準エラーに 1 行出ます。

同じ名前が 2 か所にあるときは、`--plugin-dir` が自分の設定より優先され、自分の設定がプロジェクトの設定より優先されます。

## どのファイルがプラグインに渡るか {#detection}

プラグインは、組み込みの形式からファイルを横取りできません。まず組み込みのファイル名と拡張子の判定が走り、どれも決めなかったときだけプラグインの拡張子を引き、そのあとに組み込みの内容判定が続きます。

プラグインが次のものを登録していると、コマンドを 1 つも実行しないうちに読み込みが失敗します。

- 組み込みの形式が使っている拡張子（`.pdf`、`.xml`、`.json` など）
- 読み込んだ別のプラグインが登録している拡張子

拡張子のないファイルや、組み込みの形式が持っている拡張子のファイルは、形式を名指しします。

```bash
docsvg survey.xml --output out --plugin-dir ./points-format --format points-format:points
```

## 形式を一覧する {#formats}

`docsvg formats` は、読み込んだプラグインの形式を、組み込みの形式のあとに `plugin` と印を付けて並べます。プラグインがなければ、出力は今までと同じです。

```bash
docsvg formats points --plugin-dir examples/plugins
```

```text
.points  |  to SVG: plugin  |  from SVG: -  |  plugin points-format 0.1.0 (points-format:points, Points)
1 format(s) matched. A = faithful, B = traced, C = rebuilt; - = unavailable.
```

## 上限 {#limits}

| 何を | 上限 | 超えたとき |
|---|---|---|
| 入力サイズ | `--max-input-mib` | `safety limit exceeded`。コマンドは起動されません |
| コマンドの実行時間 | `timeoutSeconds` | コマンドを止めます。`safety limit exceeded` |
| 標準出力 | 64 MiB | コマンドを止めます。`safety limit exceeded` |
| ページ数 | `--max-pages` | `safety limit exceeded` |
| 各ページ | `.svg` の入力と同じ検査 | `invalid input` |
| 0 以外の終了コード、異常終了 | | 標準エラーの先頭を付けたエラー |

失敗した変換は何も残しません。出力フォルダは作られません。

`docsvg` は、自分が起動したコマンドを止めます。そのコマンドが起動した別のプロセスまでは追いませんが、それを待つこともありません。コマンドが実行中にすること（開くファイル、使うネットワーク）は制限されません。

## Rust から {#rust}

feature を有効にすると、ライブラリも同じフォルダを読み込めます。

```rust
use document_svg::plugin::{Converter, PluginSources, load_plugins};

let loaded = load_plugins(&PluginSources::from_environment(vec!["./points-format".into()]))?;
let mut builder = Converter::builder();
for plugin in &loaded.plugins {
    builder = builder.plugin(plugin)?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` はマニフェストを読むだけです。`Plugin::load` と `plugins_in` は、設定ファイルを見ずにフォルダを読み込みます。

## プラグインが使われないところ {#scope}

- `docsvg mcp`、`docsvg library add`、`docsvg prompt` などのサブコマンドは、組み込みの形式だけで変換します。
- Node、Python、ブラウザーのパッケージはプラグインに対応していません。
- プラグインはファイルを SVG に読み込むものです。`docsvg reverse` のプラグインはありません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **標準出力にほかのものを書く。** JSON の前にデバッグ用の `print` があると、答えが読めなくなります。診断は標準エラーに出してください。

> [!WARNING]
> **コマンドの中の相対パス。** コマンドは `docsvg` を起動した場所ではなく、プラグインのフォルダで動きます。渡された入力の絶対パスを使い、自分のファイルには `${DOCSVG_PLUGIN_ROOT}` を使ってください。

> [!WARNING]
> **上限なしで読む。** `--max-input-mib` はコマンドの起動前に確かめますが、コマンドの中のループやメモリはコマンド自身の責任です。組み込みの読み込みについて[どの読み込み処理も守る上限](contributing-format.md#limits)が説明しているように、読む量に上限を付けてください。

> [!WARNING]
> **拡張子を上書きできると思う。** `.xml` を読むプラグインは読み込めません。ファイルに別の拡張子を付けるか、`--format` を使ってください。

## 関連ページ {#related}

- [フォーマットを追加する](contributing-format.md): リポジトリに読み込み処理を足す方法と、Rust から登録する方法。
- [コマンドラインで使う](cli.md): `docsvg` のすべてのオプション。
- [変換レポート](reports.md): `conversion.json` の中身。
