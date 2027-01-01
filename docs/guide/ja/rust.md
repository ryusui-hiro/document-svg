# Rust

`document-svg` クレートは変換器そのもので、プロセスを起動せずに Rust プログラムの中で変換するために使います。

コマンド、Python パッケージ、npm パッケージは、その上に載った薄い層です。API ドキュメントの全体は [docs.rs](https://docs.rs/document-svg) にあります。

## 始める前に {#before}

- Rust 1.89 以降（stable）。
- `Cargo.toml` にクレートを追加します。

```bash
cargo add document-svg
```

> [!IMPORTANT]
> 公開 API は、クレートのルート（下で紹介する関数、そのオプションとレポートの型、`Error`）と、`ir`、`svg`、`svgz`、`vectorize` の各モジュールです。それ以外のモジュールにはフォーマットごとの読み込み処理が入っていて、リリースの間で変わることがあります。

## ファイルをフォルダに変換する {#convert-path}

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let options = ConvertOptions {
        jobs: 4,
        max_pages: 200,
        ..ConvertOptions::default()
    };
    let report = convert_path("report.pdf", "out/report", &options)?;

    println!("{}: {} pages", report.source_format, report.page_count);
    for page in &report.pages {
        if !page.warnings.is_empty() {
            println!("page {}: {:?}", page.number, page.warnings);
        }
    }
    Ok(())
}
```

`convert_path` は、新しいフォルダか空のフォルダに `page-NNNN.svg` と `conversion.json` を書き出し、同じレポートを `ConversionReport` として返します。`ConversionReport` は `serde::Serialize` を実装しています。

## メモリ上のデータから変換する {#convert-bytes}

`convert_bytes` は、すでにメモリ上にある文書を読み込み、各ページを描画し終えた時点で順に渡します。ディスクには一切触れないので、サーバーや WebAssembly に向いています。

```rust
use document_svg::{convert_bytes, ByteConvertLimits, ConvertOptions};

fn pages_of(name: &str, bytes: &[u8]) -> document_svg::Result<Vec<String>> {
    let options = ConvertOptions {
        max_input_bytes: 20 * 1024 * 1024,
        max_pages: 50,
        ..ConvertOptions::default()
    };
    let mut pages = Vec::new();
    let report = convert_bytes(name, bytes, &options, ByteConvertLimits::default(), |page| {
        pages.push(page.svg);
        Ok(())
    })?;
    eprintln!("{} pages, {} warnings", report.page_count, report.warnings.len());
    Ok(pages)
}
```

- `name` は、パスの場合と同じく、拡張子からフォーマットを決めるためだけに使います。
- コールバックは、`number`、`svg`、`width_points`、`height_points`、`warnings` を持つ `SvgPage` を受け取ります。コールバックからエラーを返すと、変換を途中で止められます。
- `ByteConvertLimits` は、メモリ上に保持する SVG の上限を決めます。`max_page_svg_bytes`（64 MiB）、`max_total_svg_bytes`（256 MiB）、検索用に抽出するテキストの上限です。

## ConvertOptions {#options}

| フィールド | デフォルト | 何をするか |
|---|---|---|
| `jobs` | `1` | 同時に変換する PDF のページ数です。 |
| `max_input_bytes` | 512 MiB | 入力の最大サイズです。 |
| `max_zip_entry_bytes` | 128 MiB | PDF や ZIP ベースのファイルの中で、展開後の 1 パートの最大サイズです。 |
| `max_pages` | `10_000` | ページ、スライド、シートの最大数です。 |
| `max_xml_events` | `5_000_000` | 1 パートあたりの XML パーサーの最大ステップ数です。 |
| `include_metadata` | `true` | 各 SVG に来歴のメタデータを入れます。 |
| `precision` | `5` | 座標の小数点以下の桁数です。 |
| `outline_embedded_pdf_text` | `false` | PDF と Word ファイルの埋め込みフォントをアウトラインとして描画します。 |
| `embed_drawio_source` | `false` | 各 SVG に draw.io のソースを残します。 |
| `raster_tones` | `8` | 画像をトレースするときの階調数です。 |
| `raster_fidelity` | `RasterFidelity::Standard` | `RasterFidelity::High` にすると、より忠実にトレースします。 |
| `svgz` | `false` | `convert_path` のみ。gzip で圧縮したページを書き出します。 |
| `stencil_paths` | 空 | draw.io の図形ライブラリです。 |

> [!TIP]
> 必ず `ConvertOptions::default()` と `..` から始めてください。こうしておくと、今後のリリースで追加されるフィールドはデフォルト値のままになります。

## SVG を別のフォーマットに書き戻す {#reverse}

```rust
use document_svg::{svg_to_document, ReverseOptions};

let report = svg_to_document("out/report", "report-review.pptx", &ReverseOptions::default())?;
println!("{} pages as {}", report.page_count, report.output_format);
```

`docsvg reverse` と同じく、出力ファイルの拡張子でフォーマットが決まります。`editable` を設定すると、PPTX、DOCX、XLSX、draw.io の出力を編集できるオブジェクトとして組み立て直します（[対象の範囲](cli.md#reverse-editable)）。

```rust
use document_svg::{svg_to_document, ReverseOptions};

let options = ReverseOptions { editable: true, ..ReverseOptions::default() };
let report = svg_to_document("out/report", "report-editable.docx", &options)?;
if let Some(summary) = &report.editable {
    println!("{} paragraphs, {} kept as pictures", summary.paragraphs, summary.element_pictures);
}
```

`ConvertOptions` と同じく、`ReverseOptions` も `..ReverseOptions::default()` で作ると、のちのバージョンで増えるフィールドが既定値のままになります。

## SVG を整理する {#transform}

```rust
use document_svg::{transform_svg, TransformOptions};

let svg = std::fs::read("out/report/page-0001.svg")?;
let options = TransformOptions { minify: true, precision: Some(2), ..TransformOptions::default() };
let small: Vec<u8> = transform_svg(&svg, &options)?;
```

## SVGZ {#svgz}

```rust
use document_svg::svgz;

let packed = svgz::compress(&svg)?;                         // gzip, deterministic output
let unpacked = svgz::decompress(&packed, 64 * 1024 * 1024)?; // bounded expansion
assert_eq!(unpacked, svg);
```

## 手元にあるグレースケールのピクセルをトレースする {#vectorize}

プログラムがすでに画像を持っている場合（カメラ、レンダラー、モデルから得たものなど）は、PNG を書き出さずにそのままトレースできます。

```rust
use document_svg::svg::{write_page, SvgOptions};
use document_svg::vectorize::{vectorize_tones_with_options, ToneTraceOptions};

fn trace(width: usize, height: usize, gray: &[u8]) -> document_svg::Result<String> {
    let mut options = ToneTraceOptions::new(4);   // four gray levels
    options.measure_accuracy = true;
    let trace = vectorize_tones_with_options(width, height, gray, &options)?;
    if let Some(accuracy) = &trace.accuracy {
        eprintln!("pixels in the wrong band: {:.2}%", accuracy.mismatch * 100.0);
    }
    let mut svg = Vec::new();
    write_page(&trace.page, &mut svg, SvgOptions::default())?;
    Ok(String::from_utf8(svg).expect("SVG is UTF-8"))
}
```

`gray` は 1 ピクセルを 1 バイトとし、行ごとに並べたものです（0 が黒）。しきい値とタイルについては[画像を SVG に](images.md#tiles)で説明しています。

## エラー {#errors}

どの関数も `document_svg::Result<T>` を返します。`Error` のバリアントを見れば、次に何をすべきかがわかります。

| バリアント | 意味 |
|---|---|
| `InvalidInput` | 入力または引数が不正です。出力フォルダが空でない場合などです。 |
| `Unsupported` | フォーマットを判別できないか、機能に対応していません。 |
| `LimitExceeded` | 安全のための上限に達しました。 |
| `Io`、`Pdf`、`Xml`、`Zip`、`Json` | その層での読み込みまたは解析に失敗しました。 |

```rust
match convert_path(input, output, &options) {
    Ok(report) => println!("{} pages", report.page_count),
    Err(document_svg::Error::LimitExceeded(why)) => eprintln!("too large: {why}"),
    Err(document_svg::Error::Unsupported(why)) => eprintln!("not supported: {why}"),
    Err(error) => return Err(error.into()),
}
```

## WebAssembly 向けにビルドする {#wasm}

`convert_bytes` は `wasm32-unknown-unknown` 向けにコンパイルできます。リポジトリの `bindings/wasm` にあるブラウザビューアは、この方法でビルドしています。WebAssembly では PDF ページの並列化（`jobs`）は効果がありません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **公開 API だけを使う。** クレートのルート、`ir`、`svg`、`svgz`、`vectorize` 以外のモジュールは、どのリリースでも変わることがあります。

> [!WARNING]
> **`cargo add` ではコマンドはインストールされない。** `docsvg` プログラムは `cargo install document-svg --locked` でビルドします。クレートを追加しても、追加されるのはライブラリだけです。

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** ファイルが入っているフォルダに対しては、`convert_path` は何も書き込む前に `Error::InvalidInput` を返します。

> [!WARNING]
> **WebAssembly では `jobs` は何もしない。** `wasm32-unknown-unknown` では PDF ページの並列化は効果がありません。[WebAssembly 向けにビルドする](#wasm)を見てください。

## 関連ページ {#related}

- [docs.rs](https://docs.rs/document-svg): API ドキュメントの全体。
- [リファレンス: Rust](https://ryusui-hiro.github.io/document-svg/reference.html#rust): 関数、オプション、エラーを 1 ページにまとめています。
- [画像を SVG に](images.md): トレーサーのしきい値、タイル、精度の測定。
- [document-svg の内部](internals.md): ページモデルと、読み込み処理の書き方。
