# document-svg の内部

このページは、読み込み処理を直す、フォーマットを追加する、SVG の書き出し処理を変えるなど、document-svg そのものに手を入れる人のためのものです。

ファイルがどのように SVG になるか、各部分がリポジトリのどこにあるか、CI と同じ方法で変更を確かめる手順を説明します。

> [!TIP]
> **開発者向けドキュメントを読む順番:** 変更の準備と確認はこのページ、変換の流れは[アーキテクチャ](architecture.md)、各部分の場所は[モジュールの地図](modules.md)、読み込み処理の追加は[フォーマットを追加する](contributing-format.md)です。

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
- **上限がある。** どの読み込みにもサイズの上限があります（`max_input_bytes`、`max_zip_entry_bytes`、`max_xml_events`、`max_pages` と、フォーマットごとの上限）。上限を超えると `Error::LimitExceeded` になります。同じ長い文字列をくり返し参照できるフォーマットでは、展開後の大きさにも上限が必要です。
- **何も動かさない。** 読み込み処理は、マクロやスクリプトを実行せず、リンクをたどらず、外部エンティティを読み込まず、URL を取得しません。描画できないものはページの警告になります。

## リポジトリの地図 {#map}

[モジュールの地図](modules.md)に、`src/` のすべてのエントリ、その役割、読み始める場所をまとめてあります。多くの変更が触れるのは次の 4 か所です。

- `src/convert.rs`: オプション、判別、フォーマットから読み込み処理への振り分け、出力フォルダー。
- `src/<family>/<format>.rs`: フォーマットごとに 1 つの読み込み処理。
- `src/svg.rs`: すべてのページが通る SVG の書き出し処理。
- `site/assets/data/formats.json`: `docsvg formats`、サイト、テストが読むフォーマットの一覧。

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
3. **振り分ける。** `convert_path_with` の `match format` に分岐を追加します。ブラウザでも動かすなら、`convert_bytes` と `detect_in_memory_format` にも追加します。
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
rm -rf /tmp/out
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

SVG の書き出し処理を変えたときは、`main` のビルドと出力を比べてください。すべてのサンプルと、生成する 4 つのファイル（200 ページの PDF、10,000 行のブック、1,500 図形の draw.io ページ、5 種類のアイコンを 300 回繰り返す draw.io ページ）について、サイズ、gzip 後のサイズ、時間、描画したピクセルの差が出ます。`--pixel-diff` は両方を resvg で、`--rsvg-convert` は librsvg でも描画します（Pillow が必要です）。見た目を変えないはずの変更なら、どちらでも差のあるピクセルは 0 のはずです。ある入力の描画ピクセルの 0.1 % を超えて差があると、スクリプトは 1 で終了します。

```bash
cargo build --release --example svg_pixel_diff
python3 scripts/benchmark-svg-output.py --before ../main/target/release/docsvg --after target/release/docsvg \
    --pixel-diff target/release/examples/svg_pixel_diff --rsvg-convert "$(command -v rsvg-convert)" --markdown
```

## バインディング {#bindings}

バインディングには解析の処理が入っていません。オプションやレポートを変えるときは、たいてい 5 か所を直します。

1. `src/convert.rs` の `ConvertOptions`。
2. `bindings/python/src/lib.rs` と `bindings/node/src/lib.rs` のオプションの対応付け。
3. `bindings/node/index.d.ts` の Node.js の型定義。
4. `bindings/python/python/document_svg/__init__.py` の Python のラッパー。
5. [開発者向けリファレンス](https://ryusui-hiro.github.io/document-svg/reference.html)。`scripts/build-site.py` が `content.json` から生成します。

Node.js は、リポジトリのルートから次のようにビルドしてテストします。

```bash
(cd bindings/node && npm ci && npm run build && npm test)
```

Python は、最初の 3 行で `bindings/python/.venv` を 1 回だけ用意します。その後は `maturin develop` と pytest だけで済みます。

```bash
cd bindings/python
python3 -m venv .venv
.venv/bin/pip install "maturin>=1.14,<2" "pytest>=8,<10"
VIRTUAL_ENV=$PWD/.venv .venv/bin/maturin develop
.venv/bin/python -m pytest tests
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
- [モジュールの地図](modules.md): `src/` のすべてのエントリと、読み始める場所。
- [フォーマットを追加する](contributing-format.md): 実際の読み込み処理を 1 つ、守っている上限とともに順を追って説明します。
- [document-svg の仕組み](concepts.md): 処理の流れの背景にある考え方。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): バインディングが公開する API。
- [アーキテクチャのメモ](../../../docs/ARCHITECTURE.md): リポジトリの設計をさらに詳しく説明します。
- [公開の手順](../../../docs/PUBLISHING.md): リリースが各レジストリに届くまで。
