# モジュールの地図

`src/` の一番上にあるすべてのエントリについて、役割と読み始める場所を、変換のどの部分に属するかでまとめて示します。

## 始める前に {#before}

- 先に[アーキテクチャ](architecture.md)を読んでください。このページは、その図の各箱の裏にあるコードを示します。
- リポジトリのクローン。下のパスをエディターで開けます。
- 公開 API を rustdoc で横に並べて見たい場合は `cargo doc --open`。

## ツリーの全体 {#overview}

```text
src/
├── lib.rs  main.rs  convert.rs  error.rs     entry points, detection, dispatch, errors
├── ir.rs  svg.rs  svg/  svgz.rs              the page model and the SVG writer and reader
├── pdf.rs  pdf/  pdf_base14.rs               PDF
├── ooxml/  document/  drawio/  diagram/       Office, ~200 document and data formats, diagrams
├── cad/  geospatial/  metafile/               CAD, CAM, 3D, simulation, GIS, EMF and WMF
├── chart/  table/  math/  qr/                 shared renderers: charts, tables, formulas, codes
├── vectorize/  jpeg2000.rs  local_resource.rs raster tracing and shared helpers
└── transform/  reverse.rs  code/              after conversion: tidy, go back, generate code
```

各読み込み処理は、そのファミリーのフォルダーにあり、`convert` 関数を 1 つ公開します。この関数は[フォーマットを追加する](contributing-format.md#entry)で順にたどっています。

## 入り口 {#entry}

| パス | 役割 | 読み始める場所 |
|---|---|---|
| `src/lib.rs` | 公開 API。Rust の呼び出し側とバインディングが使えるもの | `pub use` の行 |
| `src/main.rs` | `docsvg` コマンドライン。引数、サブコマンド、終了コード | `Cli` 構造体 |
| `src/convert.rs` | `ConvertOptions`、`SourceFormat::detect`、フォーマットから読み込み処理への振り分け、`PageSink`、`convert_path`、`convert_bytes`、`read_limited_file` | `convert_path` |
| `src/error.rs` | `Error` と、各バリアントが表示するメッセージの接頭辞 | `impl Display for Error` |

## ページモデルと SVG {#model}

| パス | 役割 | 読み始める場所 |
|---|---|---|
| `src/ir.rs` | `Page`、`Node`、`Paint`、`Stroke` など、すべての読み込み処理が作るモデル | `pub struct Page` |
| `src/svg.rs` | `write_page` と `SvgOptions`。SVG のテキストを書くのはここだけです | `pub fn write_page` |
| `src/svg/` | SVG の読み戻し（`reader.rs`）、色と形状。`reverse` と `transform` が使います | `reader.rs` |
| `src/svgz.rs` | gzip で圧縮した `.svgz` の読み書き | `encoder` |

## 読み込み処理 {#readers}

| パス | 読むもの |
|---|---|
| `src/pdf.rs`, `src/pdf/`, `src/pdf_base14.rs` | PDF。コンテンツストリーム、フォント、画像、注釈と、14 の標準フォントの文字幅 |
| `src/ooxml/` | PowerPoint、Excel、Word。古い `.xls` とバイナリの `.xlsb` も含みます。ZIP パッケージの読み込み処理 `package.rs` もここにあります |
| `src/document/` | 約 200 の小さなフォーマット。HTML、EPUB、データと設定のファイル、BPMN、科学や医療のフォーマット |
| `src/drawio/` | draw.io の図と、その図形、ラベル、辺、ステンシル |
| `src/diagram/` | Graphviz DOT、Mermaid、D2、PlantUML、Excalidraw と、階層型のレイアウト |
| `src/cad/` | DXF、DWG、STEP、IGES、IFC、メッシュ、PCB、G-code、シミュレーションのフォーマットと、`reverse` 用の CAD の出力 |
| `src/geospatial/` | GeoJSON、Shapefile、GeoPackage、KML、GPX などの GIS のフォーマットと、上限のある XML ツリー `xml_tree.rs` |
| `src/metafile/` | Windows の EMF と WMF |
| `src/chart/`, `src/table/`, `src/math/`, `src/qr/` | グラフ、ページ分割付きの表、LaTeX の数式、QR コードとバーコードの共通の描画処理 |
| `src/vectorize/` | PNG、JPEG などのラスター画像をトレースしてベクターのパスにする処理 |
| `src/jpeg2000.rs` | JPEG 2000 の画像のヘッダーを、上限の範囲で読む処理 |
| `src/local_resource.rs` | 入力が自分からの相対パスで指すファイルを、そのフォルダーの外に出ずに解決する処理 |

> [!TIP]
> ある拡張子の読み込み処理を探すには、`src/convert.rs` でその拡張子を引用符付きで検索します。たとえば `"dxf" =>` です。そのあと、`convert_path_into` の `match format` の分岐が、読み込み処理のモジュール名を示します。

## 変換のあと {#after}

| パス | 役割 |
|---|---|
| `src/transform/` | `transform_svg`。縮小、数値の丸め、色の変更、レスポンシブ化。`docsvg transform` は `src/svgz.rs` を通して SVGZ の読み書きもします |
| `src/reverse.rs` | `svg_to_document`。SVG のページを Office、PDF、draw.io、画像にします。`src/cad/` を通して CAD と 3D のファイルにもします |
| `src/code/` | SVG を React（JSX または TSX）、Vue、Svelte、HTML のコードや、データ URI にします |

## src/ の外 {#outside}

| パス | 役割 |
|---|---|
| `bindings/python`, `bindings/node`, `bindings/wasm` | 薄いバインディングです。オプション、レポート、エラーを変換して、同じ Rust の関数を呼び出します |
| `tests/*.rs` | Rust の結合テスト。たとえば `conversion.rs`、`reverse.rs`、`visual_verification.rs` |
| `tests/test_*.py` | スクリプト、サイト、サンプル、リリースのチェック |
| `scripts/` | サンプル、サイト、図のビルド、インストーラー、リリースのチェック |
| `site/assets/data/formats.json` | `docsvg formats`、サイト、テストが読むフォーマットの一覧 |

## どこを見ればよいか {#where}

| 変えたいもの | 見る場所 |
|---|---|
| ファイルをどの読み込み処理に渡すか | `src/convert.rs` の `SourceFormat::detect` |
| 1 つのフォーマットが何を描き、何を警告するか | `src/<family>/` にあるその読み込み処理と、`formats.json` のエントリ |
| すべてのページの SVG の書き方 | `src/svg.rs` |
| 上限のデフォルト値 | `src/convert.rs` の `ConvertOptions`。読み込み処理ごとの上限は、その `MAX_*` 定数 |
| コマンドラインのオプション | `src/main.rs`。そのあと `content.json` の開発者向けリファレンス |
| Python や Node.js のオプション | `bindings/python/src/lib.rs` または `bindings/node/src/lib.rs` と、それぞれの型定義 |
| `reverse` が書き出すもの | `src/reverse.rs`。CAD と 3D の出力は `src/cad/` |

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **`src/document/` は 1 つのモジュールではない。** 各ファイルがそれぞれ独立した読み込み処理です。フォルダー全体ではなく、自分のフォーマットのファイルを読んでください。

> [!WARNING]
> **非公開のモジュールは公開 API ではない。** `convert`、`drawio`、`ooxml`、`pdf`、`reverse` は `src/lib.rs` で非公開です。呼び出し側とバインディングにとって安定しているのは、`lib.rs` が再公開しているものだけです。

> [!WARNING]
> **このページを完全に保つ。** `src/` のエントリがどれかの言語のこのページから抜けていると、`tests/test_site.py` が失敗します。

## 関連ページ {#related}

- [document-svg の内部](internals.md): 準備、CI が実行するチェック、バインディング、リリース。
- [アーキテクチャ](architecture.md): 変換がこれらのモジュールをどう流れるか。
- [フォーマットを追加する](contributing-format.md): 読み込み処理の追加を、順を追って説明します。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): 呼び出し側のための公開 API。
