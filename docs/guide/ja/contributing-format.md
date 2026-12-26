# フォーマットを追加する

Java の `.properties` ファイルの実際の読み込み処理を、最初に読むバイトから動作を守るテストまでたどり、新しいフォーマットで写すべき形を示します。

## 始める前に {#before}

- 先に [document-svg の内部](internals.md)と[アーキテクチャ](architecture.md)を読んで、リポジトリの地図と、読み込み処理がどこにあるかを確かめてください。
- 新しいフォーマットの小さなファイルを、自分で書いて用意します。サンプルとテストの入力になるので、他人のファイルは使えません。
- 手元のクローンで、作業の前に `cargo test --workspace --locked` が通ること。

## 入り口 {#entry}

どの読み込み処理にも、このシグネチャの関数が 1 つあります。`.properties` の場合の全体は次のとおりです。

```rust src/document/properties.rs
pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_PROPERTIES_BYTES),
        "Java properties input",
    )?;
    let (rows, warnings) = parse_properties(&bytes)?;
    if options.max_pages == 0 {
        return Err(Error::LimitExceeded(
            "Java properties conversion requires at least one page; max_pages is zero".into(),
        ));
    }
    let blocks = rows_to_blocks(&rows)?;
    let mut page_sink = PropertiesPageSink {
        inner: sink,
        warnings: &warnings,
    };
    render_blocks_to_pages(&blocks, &mut page_sink, options)?;
    Ok(warnings)
}
```

上から順に読んでください。ほとんどの読み込み処理は、同じ 4 つのステップでできています。

1. **上限をかけて読む。** 上限は、呼び出し側の `max_input_bytes` と、フォーマット自身の上限のうち小さいほうです。
2. **ただのデータに解析する。** `parse_properties` は行と警告を返し、SVG には一切触れません。
3. **ページ数の上限を確かめる。** 何かを描く前に確かめます。
4. **ページをシンクに渡す。** この読み込み処理は、共通の表描画 `render_blocks_to_pages` を使います。図を描くフォーマットは、自分で `Page` の値を作り、ページごとに `sink.consume(page)` を呼びます。

## 手を入れる 5 か所 {#checklist}

1. **読み込み処理**。`src/<family>/<name>.rs` に、上の `convert` 関数を置きます。`src/document/mod.rs` が `pub mod properties;` としているように、そのファミリーの `mod.rs` で宣言します。
2. **判別と振り分け。** `SourceFormat` にバリアントを追加し、`src/convert.rs` のそのファミリーの表に `FormatSpec` のエントリを足します。エントリにはフォーマット名、そのフォーマットを選ぶ拡張子、呼び出す読み込み処理を書きます。`SourceFormat::detect` も振り分けも、ここを見てフォーマットを見つけます。

   ```rust src/convert.rs
   const SETTINGS_AND_TABLE_FORMATS: &[FormatSpec] = &[
   // …
   FormatSpec {
       format: SourceFormat::Properties,
       name: "JAVA PROPERTIES",
   // …
       extensions: &["properties"],
       convert: crate::document::properties::convert,
   },
   ```

3. **フォーマットの一覧。** `site/assets/data/formats.json` にエントリを追加します。拡張子、評価（`A`、`B`、`C`、`D`）、`reverse`、上限を書いた英語・日本語・中国語の注記を持たせます。`docsvg formats` と[フォーマットのページ](https://ryusui-hiro.github.io/document-svg/formats.html)はここから作られます。
4. **サンプル。** `scripts/make_samples.py` に、小さな合成ファイルを書き出す `build_<name>` 関数を追加し、表に登録します。

   ```python scripts/make_samples.py
   "sample.properties": build_properties,
   ```

5. **テスト**。`tests/` に追加します。内容は[テストする](#test)で説明します。

## どの読み込み処理も守る上限 {#limits}

どの上限も、超えると `Error::LimitExceeded` になります。パニック、終わらないループ、巨大なメモリの確保にはなりません。読み込み処理が省いてはいけない上限は次のとおりです。

### 入力のサイズ {#input-size}

`read_limited_file` は、上限より 1 バイト多い量までしか読みません。そのため、巨大なファイルでもかかるコストは上限の分だけです。

```rust src/convert.rs
pub(crate) fn read_limited_file(path: &Path, max_bytes: u64, context: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "{context} exceeds maximum bytes ({max_bytes})"
        )));
    }
    Ok(bytes)
}
```

> [!IMPORTANT]
> 入力に `std::fs::read` を使ってはいけません。`read_limited_file` か、`ZipPackage` のような上限のある読み込み方を、呼び出し側のオプションとフォーマットの上限のうち小さいほうで使ってください。

### ファイルの中の数 {#counts}

小さなファイルでも、100 万行を記述できます。読み込み処理の先頭で、数ごとに名前の付いた上限を定めます。

```rust src/document/properties.rs
const MAX_PROPERTIES_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PROPERTIES_LINES: usize = 100_000;
const MAX_PROPERTIES_LINE_BYTES: usize = 1024 * 1024;
const MAX_PROPERTIES_LOGICAL_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_ROWS: usize = 200_000;
const MAX_PROPERTIES_SCALAR_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_PATH_BYTES: usize = 4 * 1024;
const MAX_PROPERTIES_RENDERED_BYTES: usize = 32 * 1024 * 1024;
```

そして、ループの中で、その上限で抑える処理より前に確かめます。

```rust src/document/properties.rs
physical_lines = physical_lines.saturating_add(1);
if physical_lines > MAX_PROPERTIES_LINES {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_LINES} physical lines"
    )));
}
```

### XML {#xml}

XML のフォーマットは、イベント数、ノード数、深さ、テキストに明示的な上限をかけて、`parse_xml_tree` で解析します。

```rust src/document/opml.rs
let root = parse_xml_tree(
    &bytes,
    &XmlLimits {
        max_events: options.max_xml_events.min(MAX_OPML_XML_EVENTS),
        max_nodes: MAX_OPML_XML_NODES,
        max_depth: MAX_OPML_XML_DEPTH,
        max_text_bytes: MAX_OPML_TEXT_BYTES,
    },
    "OPML",
)?;
```

文書型宣言はそもそも受け付けないので、エンティティが展開されたり取得されたりすることはありません。

```rust src/geospatial/xml_tree.rs
Event::DocType(_) => {
    return Err(Error::InvalidInput(format!(
        "{context} document type declarations are not supported"
    )));
}
```

> [!IMPORTANT]
> 深く入れ子になったファイルでスタックがあふれるのを防ぐのは `max_depth` です。自分で木を再帰的にたどる読み込み処理には、それとは別に深さの上限が必要です。

### ZIP パッケージ {#zip}

パッケージは呼び出し側のエントリごとの上限を付けて開き、パートを 1 つずつ読みます。ディスクに展開してはいけません。

```rust src/document/epub.rs
let mut archive = ZipPackage::open(path, options.max_zip_entry_bytes)
    .map_err(|error| Error::InvalidInput(format!("failed to open EPUB archive: {error}")))?;
```

### まとめ {#limit-table}

| 上限 | 出どころ | 達したとき |
|---|---|---|
| 入力のバイト数 | `options.max_input_bytes`。フォーマットの上限で抑えます | 解析の前に `Error::LimitExceeded` |
| ZIP のエントリごとのバイト数 | `options.max_zip_entry_bytes` | そのパートで `Error::LimitExceeded` |
| XML のイベント数 | `options.max_xml_events`。フォーマットの上限で抑えます | 解析中に `Error::LimitExceeded` |
| ページ数 | `options.max_pages` | 文書がそれより多くのページを必要とするときに `Error::LimitExceeded` |
| 項目数、行数、深さ、テキスト | 読み込み処理の `MAX_*` 定数 | 上限の名前を含む `Error::LimitExceeded` |

## エラーと警告 {#errors}

エラーは、何が起きたかで選んでください。呼び出し側は、メッセージの先頭を見て何をすべきかを判断します。

| バリアント | メッセージの先頭 | 使う場面 |
|---|---|---|
| `Error::InvalidInput` | `invalid input:` | ファイルがこのフォーマットではないか、壊れている。 |
| `Error::Unsupported` | `unsupported input:` | ファイルは正しいが、読み込み処理が扱わないバージョンや機能を使っている。 |
| `Error::LimitExceeded` | `safety limit exceeded:` | 上のいずれかの上限に達した。 |

```rust src/document/opml.rs
if root.name != "opml" {
    return Err(Error::InvalidInput("OPML XML root must be opml".into()));
}
let version = root.attribute("version").unwrap_or_default();
if version != "1.0" && version != "2.0" {
    return Err(Error::Unsupported(format!(
        "OPML version '{version}' is unsupported; expected 1.0 or 2.0"
    )));
}
```

読み込み処理が読んだのに描画しないものは、エラーではなく警告にします。`.properties` の読み込み処理はシンクを包み、どのページにも文書の警告とフォーマット名が付くようにしています。

```rust src/document/properties.rs
impl PageConsumer for PropertiesPageSink<'_> {
    fn consume(&mut self, mut page: crate::ir::Page) -> Result<()> {
        page.source_format = "properties".into();
        if page.title.is_empty() {
            page.title = "Java properties".into();
        }
        for warning in self.warnings {
            page.warn(warning.clone());
        }
        self.inner.consume(page)
    }
}
```

`page.warn` は重複を捨てるので、行ごとに出した警告も `conversion.json` には 1 回だけ載ります。

## 毎回同じ出力 {#determinism}

同じ入力からは、同じバイト列ができなければなりません。値を探すのに `HashMap` を使うのはかまいませんが、出力の順序はファイルから決めます。この読み込み処理は、位置を `HashMap` に、行を `Vec` に持ちます。

```rust src/document/properties.rs
if rows.len() >= MAX_PROPERTIES_ROWS {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_ROWS} distinct keys"
    )));
}
key_positions.insert(key.clone(), rows.len());
rows.push(PropertyRow { key, value });
```

> [!TIP]
> サンプルを 2 つのフォルダに 2 回変換し、`diff -r` で比べてください。違いがあれば、それはバグです。

## テストする {#test}

テストは少なくとも 2 つ追加します。サンプルを変換して出力を確かめるテストと、壊れた入力や大きすぎる入力を渡して正しいエラーになることを確かめるテストです。`.properties` のテストは、レポート、テキスト、そしてページに実際に何かが描かれていることを確かめます。

```rust tests/visual_verification.rs
let report = convert_path(&input, &output, &ConvertOptions::default())?;
assert_eq!(report.source_format, SourceFormat::Properties);
assert_eq!(report.page_count, 1);
assert!(
    report
        .warnings
        .iter()
        .any(|warning| warning.contains("duplicate"))
);
let svg = fs::read(output.join("page-0001.svg"))?;
let text = std::str::from_utf8(&svg)?;
assert!(text.contains("Café"));
```

作業中はそのテストだけを実行し、最後に CI が実行するものをすべて実行します。

```bash
cargo test --locked --test visual_verification java_properties
./scripts/check-local.sh
```

## リポジトリの外に置く場合 {#external}

このリポジトリに入れられない読み込み処理（社内だけの形式や、ライセンスが合わない形式）は、別のクレートから登録できます。cargo の feature `format-plugins` です。**不安定な機能**で、既定の feature には入っていません。安定させるまでは semver の対象外なので、マイナーリリースで変わることがあります。

```toml
[dependencies]
document-svg = { version = "2", features = ["format-plugins"] }
```

```rust
use document_svg::ir::Page;
use document_svg::plugin::{BoundedInput, Converter, ExternalFormat, PageOutput};
use document_svg::{ConvertOptions, Result};

fn read_plan(
    input: &mut BoundedInput<'_>,
    _options: &ConvertOptions,
    pages: &mut dyn PageOutput,
) -> Result<Vec<String>> {
    let bytes = input.read_all()?; // Error::LimitExceeded past max_input_bytes
    let mut page = Page::new(1, 320.0, 180.0, "ACME PLAN");
    page.title = format!("{} bytes", bytes.len());
    pages.push_page(page)?; // Error::LimitExceeded past max_pages
    Ok(Vec::new()) // warnings about the document as a whole
}

fn main() -> Result<()> {
    let converter = Converter::builder()
        .format(ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], read_plan)?)?
        .build();
    let report = converter.convert_path("site.aplan", "out", &ConvertOptions::default())?;
    println!("{}", report.source_format); // acme-plan
    Ok(())
}
```

`Converter::convert_path` は、登録した形式が加わった `convert_path` です。同じページと同じ `conversion.json` を書き、`source_format` には登録した形式の ID が入ります。何も登録していない `Converter` は `convert_path` とまったく同じに動きます。`examples/external_format.rs` に、そのまま写せる読み込み処理が丸ごとあります。

リポジトリの中の読み込み処理と違うところ：

- **パスではなくバイト列を受け取ります。** `BoundedInput::read_all` と `BoundedInput::reader` は、`max_input_bytes` より大きいファイルを `Error::LimitExceeded` で断ります。
- **ページは `PageOutput` に渡します。** 届いた順に番号を付け、`max_pages` を超えたページを `Error::LimitExceeded` で断ります。
- **[どの読み込み処理も守る上限](#limits)のそれ以外は、自分で守ります。** 読み込み処理の中のループやメモリ確保までは、このクレートからは止められません。
- **読み込み処理のパニックはエラーになります。** 呼び出し側は落ちません（`panic = "abort"` のビルドを除く）。

判定を横取りすることはできません。まず組み込みのファイル名・語尾・拡張子の判定が走り、どれも決めなかったときだけ登録した拡張子を引き、そのあとに組み込みの内容判定が続きます。組み込みの形式が使っている拡張子（記述子、ファイル名の語尾、内容で決める規則、`.xml` や `.json` のような手書きの判定）を登録するとエラーになります。2 つの外部の形式が同じ拡張子を登録してもエラーです。拡張子のないファイルや、組み込みの形式が持っている拡張子のファイルは、形式を名指しします：`converter.convert_as("acme-plan", input, output, &options)`。

Rust を書かずに `docsvg` の利用者が形式を足せるようにするには、マニフェストとコマンドを入れたフォルダにまとめます。[形式プラグイン](format-plugins.md)を見てください。

外部の形式は拡張子だけで選ばれ、`formats.json` には載らず、ブラウザー版と `convert_bytes` では使えません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **上限なしで読む。** `std::fs::read`、`take` なしの `read_to_end`、ファイル自身が書いた数に応じて伸びる `Vec` は、どれも小さなファイルに際限なくメモリを使わせます。[どの読み込み処理も守る上限](#limits)を見てください。

> [!WARNING]
> **処理したあとで数える。** 行を追加する前、子に降りる前に上限を確かめてください。カウンターには `saturating_add` を使い、オーバーフローで値が一周して確認をすり抜けないようにします。

> [!WARNING]
> **ファイルが指す先をたどる。** 外部エンティティを解決したり、リンク先のファイルを開いたり、URL を取得したりしてはいけません。リンクはテキストとして表示し、読み込まなかったものを警告で伝えてください。

> [!WARNING]
> **出力の順序をハッシュマップから決める。** `HashMap` や `HashSet` を走査すると、SVG が実行のたびに変わります。[毎回同じ出力](#determinism)のように、ファイルの順序の `Vec` を持ってください。

> [!WARNING]
> **`formats.json` に載っていないフォーマット。** `docsvg formats` はこのファイルを組み込み、サイトと `tests/test_site.py` もこれを読みます。ここに載っていない読み込み処理は、誰にも見つけられません。

## 関連ページ {#related}

- [document-svg の内部](internals.md): ページモデル、読み込み処理のルール、CI が実行するチェック。
- [アーキテクチャ](architecture.md): 判別と SVG の書き出し処理の間で、読み込み処理がどこにあるか。
- [モジュールの地図](modules.md): 新しい読み込み処理をどのフォルダーに置くか。
- [対応フォーマット](https://ryusui-hiro.github.io/document-svg/formats.html): すべてのフォーマットの評価、上限、書き戻せるかどうか。
- [アーキテクチャのメモ](../../../docs/ARCHITECTURE.md): 各読み込み処理の上限と、省いているものを、フォーマットごとにまとめています。
