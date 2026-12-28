# 形式プラグイン

形式プラグインは、このリポジトリの外にあるファイル形式を `docsvg` に教えるものです。形式の名前と、それを読むコマンドを書いたマニフェスト付きのフォルダです。`docsvg` はフォルダを見つけて形式を登録し、その形式のファイルを変換するときにコマンドを実行します。

社内だけの形式や、ライセンスの都合でこのリポジトリに入れられない形式に使います。プラグインは**不安定な機能**です。マニフェストとコマンドとのやりとりは、安定と宣言するまでに変わることがあります。リリースで配っている `docsvg` のバイナリはプラグインを読み込めます。ソースからビルドする `docsvg` には cargo の feature `format-plugins` が必要で、Node・Python・ブラウザのパッケージはプラグインに対応していません。組織は自分たちのマシンでプラグインを制限できます（[管理者向け](#enterprise)）。

> [!WARNING]
> **プラグインのコマンドは、あなたの権限でそのまま動きます。サンドボックスはありません。** プラグインを読み込むことは、他人のプログラムを自分のファイルに対して実行することです。信頼できるプラグインだけを読み込み、先にマニフェストを読んでください。実行されるプログラムの名前が書いてあります。

## はじめる前に {#before}

- プラグインを読み込める `docsvg`：リリースのバイナリ、または feature 付きでビルドしたもの（`cargo build --release --features format-plugins --bin docsvg`、`cargo install document-svg --locked --features format-plugins`）。feature を付けずにビルドしたものには `--plugin-dir` も `docsvg plugins` もなく、プラグインの設定も読みません。どちらなのかは `docsvg plugins` を実行するとわかります。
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
| `formats[].command` | 必須 | 実行するプログラム。`python3` のような名前だけのものは `PATH` から探し、絶対パスはそのプログラムを指します。それ以外のパス（`./bin/read`、`bin/read`）はプラグインのフォルダから取ります。直接でもリンク経由でも、フォルダの外へ出るパスは断ります。シェルは通しません。 |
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
  "trustedProjects": ["/srv/work/site-a"]
}
```

設定フォルダは、`$DOCSVG_CONFIG_DIR` があればそれ、なければ `$XDG_CONFIG_HOME/docsvg`、なければ `~/.config/docsvg`（Windows は `%APPDATA%\docsvg`）です。`plugins/` に置いてあるだけのプラグインは読み込まれません。`"名前": false` で無効にできます。

**プロジェクトごと：`.docsvg/settings.json`。** プロジェクトは、`docsvg` を実行するフォルダの `.docsvg/plugins/<名前>/` にプラグインを持ち、`.docsvg/settings.json` で有効にできます。このファイルは、**自分の設定ファイルの `trustedProjects` にそのプロジェクトのフォルダが書かれているときだけ**読まれます。リポジトリを clone してその中で `docsvg` を実行しただけで、リポジトリのコマンドが動くことはありません。信頼されていないプロジェクトの設定は読み飛ばされ、そのことが標準エラーに 1 行出ます。

同じ名前が 2 か所にあるときは、`--plugin-dir` が自分の設定より優先され、自分の設定がプロジェクトの設定より優先されます。[管理ポリシー](#enterprise)のあるマシンでは、そのポリシーがこの 3 つすべてより優先されます。結果は `docsvg plugins` で確かめられます（[何が読み込まれるか、なぜかを見る](#plugins-command)）。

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
1 format(s) matched. A = drawn, B = traced, C = rebuilt, D = summary only; - = unavailable.
```

## 何が読み込まれるか、なぜかを見る {#plugins-command}

`docsvg plugins` は、見つけられるプラグインをすべて並べます。`--plugin-dir` のもの、設定ファイルが名前を挙げているもの、`plugins/` フォルダに置いてあるだけのものです。それぞれについて、変換のときに読み込まれるかどうかと、その理由を示します。何も実行しません。

```bash
docsvg plugins --plugin-dir examples/plugins
```

```text
Managed policy: none (/etc/docsvg/managed-settings.json does not exist)
Plugins:
  points-format 0.1.0  |  enabled  |  plugin-dir
    loaded for this run by --plugin-dir examples/plugins
    folder: /srv/work/document-svg/examples/plugins/points-format
    manifest sha256: 42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee
    folder sha256: fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a
    formats: points-format:points (.points)
```

各プラグインの 1 行目の最後の語が理由です。`docsvg plugins --json` は同じ一覧をプログラム向けに出します。理由は `reason`、説明の文は `detail` に入ります。

| 理由 | 読み込み | 意味 |
|---|---|---|
| `plugin-dir` | される | この実行の `--plugin-dir` で指定した。 |
| `user-settings` | される | 自分の `settings.json` で有効にした。 |
| `project-settings` | される | 信頼したプロジェクトの `.docsvg/settings.json` で有効にした。 |
| `not-enabled` | されない | `plugins/` フォルダにあるが、どの設定ファイルも有効にしていない。 |
| `disabled-in-user-settings`、`disabled-in-project-settings` | されない | そのファイルで `false` にしてある。 |
| `untrusted-project` | されない | プロジェクトの設定が有効にしているが、自分の設定の `trustedProjects` にそのプロジェクトがない。 |
| `replaced-by-plugin-dir` | されない | 同じ名前のプラグインが `--plugin-dir` から来ていて、そちらを使う。 |
| `missing`、`invalid-manifest`、`name-mismatch`、`invalid-name` | されない | 有効にしてあるが、フォルダかマニフェストが使えない。変換は同じメッセージで止まる。 |
| `managed-plugins-disabled`、`managed-blocked`、`managed-not-allowed`、`managed-pin-mismatch`、`managed-plugin-dir-not-allowed`、`managed-project-settings-not-allowed` | されない | [管理ポリシー](#enterprise)が断っている。 |
| `managed-policy-invalid` | されない | 管理設定ファイルが読めないため、何も読み込まれない。 |

## 管理者向け：管理ポリシー（Enterprise） {#enterprise}

組織は、**管理設定ファイル**で、自分たちのマシンの上でプラグインに何を許すかを決められます。Claude Code の管理設定（managed settings）と同じ考え方です。このファイルの値は、利用者の設定、プロジェクトの設定、`--plugin-dir`、プラグインのマニフェストのどれよりも優先されます。どれからも緩められません。

| OS | ファイル |
|---|---|
| Linux | `/etc/docsvg/managed-settings.json` |
| macOS | `/Library/Application Support/docsvg/managed-settings.json` |
| Windows | `C:\ProgramData\docsvg\managed-settings.json`。このファイルがなければ `%ProgramData%\docsvg\managed-settings.json` |

フォルダとファイルは、管理者だけが書き込めるように作ってください（Linux なら所有者 `root`、モード `0644`）。`docsvg` はファイルの所有者を確かめません。このファイルがないマシンにはポリシーがなく、プラグインはこのページのほかの節のとおりに動きます。

```json
{
  "plugins": {
    "enabled": true,
    "allowedPlugins": [
      "points-format",
      { "name": "acme-formats", "version": "1.4.0", "folderSha256": "fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a" }
    ],
    "blockedPlugins": ["old-reader"],
    "allowPluginDir": false,
    "allowProjectSettings": false,
    "maxTimeoutSeconds": 30,
    "maxOutputBytes": 8388608,
    "auditLog": "/var/log/docsvg/plugins.jsonl"
  }
}
```

| キー | 書かないとき | 働き |
|---|---|---|
| `plugins.enabled` | `true` | `false` にすると、プラグインを 1 つも読み込みません。設定ファイルからも `--plugin-dir` からもです。 |
| `plugins.allowedPlugins` | すべてのプラグイン | 並べたプラグインだけを読み込みます。項目は名前、または `name` と、任意の `version`・`sha256`・`folderSha256` を持つオブジェクトです。これらを書くと、マニフェストの `version`、`plugin.json` の SHA-256、フォルダ全体のハッシュがそれと同じものだけを読み込みます（[プラグインを固定する](#pin)）。同じ名前の項目をいくつか書くと、どれかに合えば読み込みます。空のリストは何も許しません。 |
| `plugins.blockedPlugins` | なし | 決して読み込まない名前。両方のリストにある名前は断ります。 |
| `plugins.allowPluginDir` | `true` | `false` にすると `--plugin-dir` を断ります。 |
| `plugins.allowProjectSettings` | `true` | `false` にすると、信頼しているかどうかにかかわらず、どのプロジェクトの `.docsvg/settings.json` も無視します。 |
| `plugins.maxTimeoutSeconds` | 600 | プラグインのコマンドが動いてよい最長の時間（1〜600 秒）。マニフェストの `timeoutSeconds` は、これより短いときだけ使われます。 |
| `plugins.maxOutputBytes` | 64 MiB | コマンドが標準出力に書いてよい最大のバイト数。組み込みの上限を下げることだけができます。 |
| `plugins.auditLog` | 記録しない | 絶対パス。プラグインのコマンドを実行するたびに、このファイルに 1 行を足します。 |

**優先順位**（上が強い）：

1. 管理ポリシー
2. `--plugin-dir`
3. 自分の `settings.json`
4. 信頼したプロジェクトの `.docsvg/settings.json`

どちらの設定ファイルにも、ポリシーを変えるキーはありません。`settings.json` に `plugins` オブジェクトを書いても無視され、システムのフォルダ以外にある `managed-settings.json` という名前のファイルは読みません。

**ポリシーがプラグインを断ったとき。** 設定ファイルが有効にしたプラグインは外され、どのキーが断ったかを標準エラーの `note:` が伝えます。実行は残りのプラグインで続きます。ポリシーが断った `--plugin-dir` は、エラーで実行を止めます。利用者がそのプラグインを名指しで頼んだからです。

**読めないファイルは、すべてを禁じます。** 管理設定ファイルがあるのに、読めない、JSON でない、値の型が違う、`plugins` の中にこの `docsvg` が知らないキーがある、のどれかのときは、プラグインを 1 つも読み込みません。プラグインを頼んだ実行は、ファイルとキーの名前を挙げたエラーで止まります。プラグインを頼まない実行は、今までどおり変換します。`plugins` の*外*にある知らないキーは無視します（後の版が節を足せるように）。

### プラグインを固定する {#pin}

`docsvg plugins` は、プラグインごとに 2 つのハッシュを出します。使うほうを `allowedPlugins` の項目に写します。

| キー | 表示 | 守る範囲 |
|---|---|---|
| `folderSha256` | `folder sha256` | プラグインのフォルダのすべてのファイル（マニフェスト、スクリプト、データ）。**こちらを使ってください。** |
| `sha256` | `manifest sha256` | `plugin.json` だけ（プログラム、引数、拡張子）。隣のスクリプトが変わっても読み込みます。 |

フォルダのハッシュは、プラグインを読み込むときと、コマンドを実行する直前に毎回確かめます。ファイルが変わる、増える、減るのどれかがあれば、コマンドは起動しません。`docsvg` を使わずに値を求めるには、プラグインのフォルダで次を実行します（macOS では `sha256sum` の代わりに `shasum -a 256`）。

```bash
find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
```

- **固定できないフォルダ**：シンボリックリンク、デバイス、ソケットがある。名前にバックスラッシュか制御文字がある。ファイルとフォルダが 10,000 個を超える。合計が 256 MiB を超える。どれに当たるかは `docsvg plugins` が示します。項目に `folderSha256` があるプラグインは、この場合は読み込みません。
- **自分のフォルダに書き込むコマンド**は、固定した値と合わなくなります。Python は、スクリプトが隣のモジュールを import すると `__pycache__` を作ります。フォルダを読み取り専用にするか、Python に `-B` を付けてください。
- **ハッシュに入らないもの**：フォルダの外のプログラムやファイル（インストール済みの `python3` など）、ファイルの権限、空のフォルダ。
- **確認してからコマンドが起動するまでの間の変更**は見つけられません。固定するプラグインは利用者が書き込めないフォルダに置き、`allowPluginDir` を `false` にしてください。
- このキーを知らない以前の `docsvg` は、ポリシー全体を理解できないものとして扱い、プラグインを 1 つも読み込みません。先に `docsvg` を更新してください。

> [!WARNING]
> **ポリシーが縛るのは `docsvg` コマンドです。サンドボックスではありません。** 許可されたプラグインは、やはり利用者の権限で動きます。別のプログラム（たとえば自分でビルドした `docsvg`）を実行できる利用者は、このファイルに縛られません。そこは OS の仕組みで守ってください。

変数 `DOCSVG_MANAGED_SETTINGS_FILE` を読むのはデバッグビルドだけで、`docsvg` 自身のテスト用です。配布しているバイナリは無視します。この変数でポリシーを配らないでください。Rust では `PluginSources::managed_settings` がファイルを指し、`PluginSources::from_environment` はシステムの場所を使います。

### 監査ログ {#audit}

`plugins.auditLog` を設定すると、プラグインのコマンドを 1 回実行するたびに、JSON オブジェクトを 1 行で足します。

```json
{"time":"2026-12-21T11:51:29Z","event":"plugin-run","plugin":"points-format","version":"0.1.0","manifestSha256":"42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee","folderSha256":null,"format":"points-format:points","input":"/srv/work/demo.points","outcome":"ok","exitCode":0,"durationMs":25,"pages":1,"limit":null}
```

| 項目 | 内容 |
|---|---|
| `time` | 実行が終わった時刻（UTC）。 |
| `event` | `plugin-run`。 |
| `plugin`、`version`、`manifestSha256` | プラグイン、マニフェストのバージョン（なければ `null`）、マニフェストの SHA-256。 |
| `folderSha256` | ポリシーがプラグインを固定しているフォルダのハッシュ。固定していなければ `null`。コマンドは、フォルダがこの値のときだけ動きます。 |
| `format` | 形式の ID（`プラグイン名:形式ID`）。 |
| `input` | 入力ファイルの絶対パス。 |
| `outcome` | `ok`、`failed`（0 以外の終了コードか異常終了）、`limit`（上限で止めた）、`invalid-output`（答えが決まった JSON でない、またはページを断った）、`not-started`（コマンドを起動できなかった、またはフォルダが固定したハッシュと違った）。 |
| `exitCode` | 終了コード。止めたとき、起動しなかったときは `null`。 |
| `durationMs` | 実行にかかった時間。 |
| `pages` | 受け取ったページ数。 |
| `limit` | `outcome` が `limit` のとき `timeout`・`output-bytes`・`pages`・`page-size` のどれか。それ以外は `null`。 |

この行には、入力ファイルの中身も、コマンドが標準出力や標準エラーに書いたものも入りません。

ファイルはコマンドを起動する前に開きます。開けないとき（フォルダがない、利用者に書き込む権限がない）は、コマンドを起動せず、実行は失敗します。そのため、`docsvg` を使う利用者がこのファイルに追記できる必要があり、それは利用者が書き換えられるということでもあります。改ざんを防ぐ必要があるなら、OS の機能で追記専用にするか、収集の仕組みに転送してください。

ポリシーがなくても、`--verbose` を付けると、その実行について同じ行を標準エラーに出します。

```bash
docsvg demo.points --output out --plugin-dir ./points-format --verbose
```

## 上限 {#limits}

| 何を | 上限 | 超えたとき |
|---|---|---|
| 入力サイズ | `--max-input-mib` | `safety limit exceeded`。コマンドは起動されません |
| コマンドの実行時間 | `timeoutSeconds`。管理ポリシーの `maxTimeoutSeconds` のほうが短ければそちら | コマンドを止めます。`safety limit exceeded` |
| 標準出力 | 64 MiB。管理ポリシーの `maxOutputBytes` のほうが小さければそちら | コマンドを止めます。`safety limit exceeded` |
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
    builder = builder.plugin_with_limits(plugin, loaded.policy.limits())?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` はマニフェストを読むだけで、そのマシンの管理ポリシーを当てはめます。`loaded.policy` がポリシーの上限と監査ログを持っています（`ConverterBuilder::plugin_with` は `AuditLog` を受け取ります）。`survey_plugins` は `docsvg plugins` が出す内容を返します。`Plugin::load` と `plugins_in` は、設定ファイルもポリシーも見ずにフォルダを読み込みます。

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
