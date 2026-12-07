# document-svg の内部

このページは、読み込み処理を直す、フォーマットを追加する、SVG の書き出し処理を変えるなど、document-svg そのものに手を入れる人のためのものです。

ファイルがどのように SVG になるか、各部分がリポジトリのどこにあるか、CI と同じ方法で変更を確かめる手順を説明します。

## 始める前に {#before}

- リポジトリのクローン、Rust 1.89 以降（stable）、サイトとサンプルのスクリプト用の Python 3。
- 考え方は先に [document-svg の仕組み](concepts.md)を読んでください。このページはコードについて説明します。
- `./scripts/check-local.sh --all` を使う場合だけ: `wasm32-unknown-unknown` ターゲット、Node.js、maturin と pytest。

## 1 つのファイルがたどる道 {#pipeline}

```text
input file
  │  SourceFormat::detect           file name first, then the contents
  ▼
reader (src/<family>/<format>.rs)   bounded parse, nothing executed or fetched
  │  sink.consume(Page)             one page at a time
  ▼
PageConsumer
  ├─ PageSink        writes page-NNNN.svg and collects a PageReport   (convert_path)
  └─ BytePageSink    hands each SvgPage to your callback              (convert_bytes, WASM)
  │  svg::write_page(&Page, writer, SvgOptions)
  ▼
page-0001.svg … + conversion.json
```

[アーキテクチャ](architecture.md)では、同じ道筋と、`transform` と `reverse` で戻る道を図で示します。

どこでも成り立つ性質が 3 つあります。変更するときもこれを守ってください。

- **ストリーミング。** 読み込み処理は、ページを描画し終えるたびにすぐ渡します。書き出し処理はそれを直列化して破棄するので、メモリ使用量は文書全体ではなく最も大きいページで決まります。
- **上限がある。** どの読み込みにもサイズの上限があります（`max_input_bytes`、`max_zip_entry_bytes`、`max_xml_events`、`max_pages` と、フォーマットごとの上限）。上限を超えると `Error::LimitExceeded` になります。クラッシュしたり、巨大なメモリを確保したりはしません。
- **何も動かさない。** 読み込み処理は、マクロやスクリプトを実行せず、リンクをたどらず、外部エンティティを読み込まず、URL を取得しません。描画できないものはページの警告になります。

## リポジトリの地図 {#map}

| パス | 中身 |
|---|---|
| `src/convert.rs` | `ConvertOptions`、`SourceFormat::detect`、フォーマットから読み込み処理への振り分け、`PageSink`、`convert_path`、`convert_bytes`、`read_limited_file` |
| `src/ir.rs` | すべての読み込み処理が作るページモデル。`Page`、`Node`、`Paint`、`Stroke`、`ClipPath`、`MaskDefinition` |
| `src/svg.rs`, `src/svg/` | `write_page` と `SvgOptions`。IR を SVG のテキストにします。`reverse` が使う SVG の読み込み処理もここにあります |
| `src/pdf.rs`, `src/pdf/` | PDF の読み込み処理（コンテンツストリーム、フォント、画像、注釈） |
| `src/ooxml/` | PPTX、XLSX、DOCX と、古いバイナリ形式の Office の読み込み処理 |
| `src/document/` | 約 200 の小さな文書やデータのフォーマット（BPMN、TOML、Jupyter、ゲノミクスなど） |
| `src/diagram/`, `src/drawio/` | グラフのレイアウトと draw.io |
| `src/cad/` | DXF、DWG、STEP、IGES、IFC、Gerber、G-code、メッシュとシミュレーションのフォーマット |
| `src/geospatial/`, `src/chart/`, `src/table/`, `src/math/` | GIS、グラフ、共通のページ分割付き表描画、数式 |
| `src/vectorize/` | ラスター画像のトレース（`vectorize_tones_with_options`） |
| `src/reverse.rs` | `svg_to_document`。SVG のページを Office、CAD、画像、コードにします |
| `src/transform/` | `transform_svg`。縮小、丸め、色の変更 |
| `src/main.rs` | `docsvg` コマンドライン |
| `bindings/python`, `bindings/node`, `bindings/wasm` | 薄いバインディングです。オプション、レポート、エラーを変換して、同じ Rust の関数を呼び出します。 |
| `site/assets/data/formats.json` | フォーマットの一覧です。`docsvg formats` がビルド時に読み込み、サイトもこれを表示するので、フォーマットを変えたらここも直してください。 |
| `scripts/make_samples.py` | `samples/` のファイルをすべて作り、変換します |
| `scripts/build-site.py` | `content.json`、`formats.json`、`docs/guide/` からサイトを作ります |
| `tests/` | Rust の結合テスト（`*.rs`）と、スクリプト、サイト、リリースを確かめる Python のテスト（`test_*.py`） |

各読み込み処理の上限と、省いているものは、[docs/ARCHITECTURE.md](../../../docs/ARCHITECTURE.md) にフォーマットごとにまとめてあります。

## ページモデル {#ir}

読み込み処理の仕事は、`Page` の値を作ることだけです。

```rust
pub struct Page {
    pub number: usize,
    pub width: f64,                 // points
    pub height: f64,                // points
    pub source_format: String,
    pub title: String,
    pub description: String,
    pub embedded_source: Option<String>,  // kept for an editable round trip (draw.io)
    pub nodes: Vec<Node>,
    pub clips: Vec<ClipPath>,
    pub masks: Vec<MaskDefinition>,
    // … patterns, warnings
}

pub enum Node {
    Path  { id, d, fill_rule, fill: Paint, stroke: Stroke, transform, clip_id, meta },
    Text  { id, x, y, runs: Vec<TextRun>, anchor, transform, opacity, stroke, clip_id, meta },
    Image { id, href, x, y, width, height, transform, opacity, clip_id, meta },
    Group { id, nodes: Vec<Node>, transform, opacity, clip_id, meta },
}
```

- 座標の単位はポイント（1/72 インチ）です。`transform` は SVG と同じ 6 つの数値によるアフィン行列です。
- `d` はページ座標で書いた SVG のパスデータです。
- `Text` は、本物のテキストを `TextRun` に入れて持ちます。フォント、サイズ、太さ、色も一緒です。PDF のテキストは各字形の x 位置も持てるので、選択範囲がずれません。
- `Image.href` はデータ URI です。読み込み処理は、画像を埋め込む前にサイズとピクセル数を確かめます。
- `page.warn("…")` でページに警告を記録します。警告はレポートに載ります。

## フォーマットを追加する {#new-format}

新しいフォーマットの多くは小さなものです。Java の `.properties` の読み込み処理 `src/document/properties.rs` は、手本にするのにちょうどよい例です。[フォーマットを追加する](contributing-format.md)で、1 行ずつたどっています。

1. **読み込み処理を書く。** `src/<family>/<name>.rs` を追加し、次のような入り口を用意します。

   ```rust
   pub(crate) fn convert(
       path: &Path,
       options: &ConvertOptions,
       sink: &mut dyn PageConsumer,
   ) -> Result<Vec<String>> {
       let bytes = read_limited_file(path, options.max_input_bytes.min(MAX_BYTES), "Example input")?;
       // parse with explicit limits, build Page values, call sink.consume(page) for each
       Ok(warnings)
   }
   ```

   文書全体の警告は戻り値で返し、ページの警告は `page.warn` で追加します。そのフォーマットではないファイルには `Error::InvalidInput` を、上限に達したときは `Error::LimitExceeded` を返します。
2. **判別できるようにする。** `SourceFormat` にバリアントを追加し、`SourceFormat::detect` に拡張子を教えます。拡張子がほかのフォーマットと重なる場合（`.dat`、`.xml`、`.sch`）は、代わりに中身を確かめます。
3. **振り分ける。** `convert_path` の `match format` に分岐を追加します（ブラウザでも動かしたい場合は、バイト列の経路にも追加します）。
4. **一覧に載せる。** `site/assets/data/formats.json` に、拡張子、評価、英語・日本語・中国語の注記を持つエントリを追加し、`docs/FORMATS.md` にも行を追加します。
5. **サンプルを用意する。** `scripts/make_samples.py` に、小さな合成ファイルを書き出す `build_<name>` 関数を追加し、サイトで表示できるようにします。他人のファイルをサンプルとしてコミットしてはいけません。
6. **テストする。** `tests/` に、小さな入力を変換して、ページ数、SVG の一部、警告を確かめるテストを追加します。壊れた入力や大きすぎる入力を渡してエラーになることを確かめるテストも追加します。

## 読み込み処理のルール {#reader-rules}

- 入力は `read_limited_file` か、上限のある読み込み方で読んでください。入力を `std::fs::read` で読んではいけません。
- XML は DTD を無効にして解析してください。外部エンティティは決して解決しないでください。
- ZIP のパートは `max_zip_entry_bytes` を付けて 1 つずつ開いてください。ディスクに展開してはいけません。
- 再帰の深さ、項目の数、出力のサイズに上限を設け、何を切り捨てたかを警告で伝えてください。
- 出力は毎回同じになるようにしてください。SVG には、ハッシュマップの走査順、タイムスタンプ、ランダムな ID を持ち込まないでください。
- 文書全体を失敗させるより、警告を出して一部だけでもページを作るほうを選んでください。描画できる有用なものが何もないときだけ失敗させます。

## 変更を確かめる {#checks}

CI（`.github/workflows/publication-check.yml`）でも同じチェックが動きます。プッシュする前に実行してください。

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`./scripts/check-local.sh` は、これらに加えてサイト、サンプル、公開のチェックを実行します。`./scripts/check-local.sh --all` は、さらに WebAssembly と、Node.js と Python のバインディングもビルドしてテストします。これには `wasm32-unknown-unknown`、`bindings/node` での `npm ci`、maturin と pytest の入った `bindings/python/.venv` が必要です。

作業中に読み込み処理の出力を手早く見るには、次のようにします。

```bash
cargo run --bin docsvg -- samples/source/sample.bpmn --output /tmp/out
cargo run --bin docsvg -- reverse /tmp/out/page-0001.svg --output /tmp/page.png
```

サンプルの見た目を変えた場合は、サンプルとサイトを作り直し、両方を目で確かめてください。

```bash
cargo build --release
python3 scripts/make_samples.py
python3 scripts/build-site.py
python3 -m http.server 4173 --directory site
```

## バインディング {#bindings}

バインディングには解析の処理が入っていません。オプションやレポートを変えるときは、たいてい 4 か所を直します。Rust の `ConvertOptions`、`bindings/python/src/lib.rs` と `bindings/node/src/lib.rs` のオプションの対応付け、`bindings/node/index.d.ts` の Node.js の型定義と `bindings/python/python/document_svg/__init__.py` の Python のラッパー、そして[開発者向けリファレンス](https://ryusui-hiro.github.io/document-svg/reference.html)です。リファレンスは `scripts/build-site.py` が `content.json` から生成します。

ローカルでビルドしてテストするには、次のようにします。

```bash
cd bindings/node && npm ci && npm run build && npm test
cd bindings/python && python3 -m venv .venv && VIRTUAL_ENV=$PWD/.venv .venv/bin/maturin develop && .venv/bin/python -m pytest tests
```

## リリース {#releases}

リリースは `.github/workflows/build-release.yml` が 8 つのターゲット向けにビルドし、`publish-*.yml` のワークフローが GitHub Releases、npm、PyPI、crates.io に公開します。手順と、各レジストリで確かめることは [docs/PUBLISHING.md](../../../docs/PUBLISHING.md) にあります。どのリリースにも `CHANGELOG.md` の項目を書き、利用者にとって何が変わったかを伝えます。測定した変更には数値を添えます。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **`cargo package` は古いビルドを残す。** `cargo package` を実行したあとは、次の `cargo test` の前に `target/package` を削除して `cargo clean -p document-svg` を実行してください。そうしないと、古いビルドに対してテストが動きます。

> [!WARNING]
> **Python のテストには、先にモジュールのビルドが必要。** pytest の前に `maturin develop` を実行してください。`No module named 'document_svg'` は、モジュールがビルドされていないという意味で、バインディングが壊れているという意味ではありません。

> [!WARNING]
> **入力を上限なしで読まない。** `std::fs::read` ではなく、`read_limited_file` か上限のある読み込み方を使ってください。[読み込み処理のルール](#reader-rules)を見てください。

> [!WARNING]
> **出力を毎回同じにする。** SVG にハッシュマップの走査順、タイムスタンプ、ランダムな ID を持ち込まないでください。持ち込むと、ページの差分がきれいに取れなくなります。

> [!WARNING]
> **他人のファイルをサンプルとしてコミットしない。** 代わりに、`scripts/make_samples.py` で小さな合成ファイルを書き出してください。

## 関連ページ {#related}

- [アーキテクチャ](architecture.md): 処理の流れと戻る道を、図で示します。
- [フォーマットを追加する](contributing-format.md): 実際の読み込み処理を 1 つ、守っている上限とともに順を追って説明します。
- [document-svg の仕組み](concepts.md): 処理の流れの背景にある考え方。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): バインディングが公開する API。
- [アーキテクチャのメモ](../../../docs/ARCHITECTURE.md): リポジトリの設計をさらに詳しく説明します。
- [公開の手順](../../../docs/PUBLISHING.md): リリースが各レジストリに届くまで。
