# アーキテクチャ

ファイルが SVG になり、また別の形式に戻るまでの道筋と、各ステップをリポジトリのどこが受け持つかを、2 枚の図で示します。

## 始める前に {#before}

- リポジトリの地図とチェックの方法は [document-svg の内部](internals.md)にあります。このページは、その内容を図にしたものです。
- 下のコマンドを `cargo run --bin docsvg --` で実行するには、リポジトリのクローンと Rust が必要です。
- リリースビルド（`cargo build --release`）は、図を描き直す場合だけ必要です。

## 1 つのファイルを最後までたどる {#trace}

次の 4 つのコマンドで、サンプルの `.properties` ファイルがこのページのすべての箱を通ります。リポジトリのルートで実行してください。

```bash
cargo run --bin docsvg -- samples/source/sample.properties --output out/properties
cargo run --bin docsvg -- transform out/properties/page-0001.svg --output out/small.svg --minify --precision 2
cargo run --bin docsvg -- reverse out/properties --output out/properties.pptx
cargo run --bin docsvg -- samples/source/sample.drawio --output out/drawio --embed-drawio-source
```

1 つ目は `page-0001.svg` と `conversion.json` を書き出し、キーの重複について警告を 1 つ出します。2 つ目はページを少し小さくします。3 つ目はページを画像としてスライドにまとめます。4 つ目は図のソースを各ページの中に残すので、`reverse out/drawio --output out/sample.drawio` で編集できる図形に戻せます。

> [!NOTE]
> docsvg は、すでにファイルが入っているフォルダーには書き込みません。もう一度実行するときは、先に `out/` を削除してください。

## ファイルから SVG ページまで {#forward}

![順方向の処理の流れ。入力ファイルの形式を判別し、1 つの読み込み処理が明示的な上限のもとでページ IR にし、SVG ファイルとして書き出すか、メモリ上で呼び出し側に渡す](../../../site/assets/diagrams/pipeline.ja.svg)

| ステップ | 場所 | 保証すること |
|---|---|---|
| 判別 | `src/convert.rs` の `SourceFormat::detect` | まずファイル名で決めます。ほかのフォーマットと共有する拡張子（`.xml`、`.dat`、`.sch`）は、先頭のバイトで見分けます。 |
| 読み込み処理 | `src/<family>/<format>.rs` | フォーマットごとに 1 つです。上限をかけて読み、何も実行せず、何も取得せず、描画できないものは警告にします。 |
| ページ IR | `src/ir.rs` | ポイント単位の `Page` と `Node` の値です。どの読み込み処理も同じモデルを作るので、書き出し処理はフォーマットについて何も知りません。 |
| シンク | `src/convert.rs` の `PageConsumer` | `PageSink` は届いたページを順に書き出し、`BytePageSink` はコールバックに渡します。書き出したページは破棄します。 |
| 書き出し処理 | `src/svg.rs` の `svg::write_page` | SVG のテキストを作るのはここだけです。同じページと同じオプションからは、同じバイト列ができます。 |

> [!IMPORTANT]
> 読み込み処理は**1 ページずつ**渡します。メモリ使用量は文書全体ではなく最も大きいページで決まります。`conversion.json` が `largest_page_ir_bytes` を報告するのはそのためです。

## コードを順にたどる {#steps}

`src/convert.rs` の `convert_path` が 1 つのファイルに対して行うことを、順に示します。コマンドラインも、Python と Node.js の `convert` 関数も、最後はここに来ます。

1. **出力フォルダーを確かめる。** まだ存在しないか、空である必要があります。そうでなければ、何も読む前に `invalid input: output directory must be empty` で失敗します。
2. **作業用のフォルダーを開く。** ページは出力先の隣にある隠しフォルダー `.docsvg-…` に書き出します。そのため、変換に失敗しても書きかけのページは残りません。
3. **入力を確かめる。** 入力は `max_input_bytes` 以下の通常のファイルである必要があります。`jobs` は 1 以上である必要があります。
4. **フォーマットを判別する。** `SourceFormat::detect` を使います。まずファイル名で決め、ほかのフォーマットと共有する拡張子は先頭のバイトで見分けます。
5. **読み込み処理を動かす。** `convert_path_into` の `match format` が、1 つの読み込み処理の `convert(input, options, &mut sink)` を呼び出します。読み込み処理はページを 1 つずつ渡し、文書の警告を返します。
6. **届いたページを書き出す。** `PageSink::consume` が `max_pages` を確かめ、`write_page` で `page-NNNN.svg`（または `.svgz`）を書き出し、ページをレポートに記録してから破棄します。
7. **レポートを書き出す。** `conversion.json` に、フォーマット、所要時間、すべてのページ、警告を書きます。
8. **公開する。** 作業用のフォルダーを、1 回の名前の変更で出力フォルダーにします。既存の空のフォルダーに出力する場合は、先にページを移し、`conversion.json` を最後に移します。そのため、`conversion.json` があれば変換は終わっています。

> [!TIP]
> ほかのプロセスが出力フォルダーを見張る場合は、最初のページではなく `conversion.json` を待ってください。最後に書き出されるのはこのファイルです。

## SVG の整形と書き戻し {#after}

![変換のあと。transform は SVG を小さくしたり色を変えたりします。reverse は SVG のページを読み、Office と PDF には各ページを画像として、draw.io にはソースが埋め込まれていれば編集できる図形として、または CAD、3D、画像、コードのファイルとして書き出します](../../../site/assets/diagrams/after.ja.svg)

- **`transform`**（`transform_svg`、`src/transform/`）は SVG を読み、SVG か SVGZ を書き出します。元のファイルは見ません。
- **`reverse`**（`svg_to_document`、`src/reverse.rs`）は SVG のページを読み、別のフォーマットにまとめます。Office ファイルと PDF には各ページがベクター画像として入るので、スライドや文書の元のテキストボックスや表は戻りません。
- **draw.io** だけが往復できます。`--embed-drawio-source` を付けると各ページが元の図を持ち、`reverse` がそれを図形として復元します。付けなかった場合、ページは図の中の画像になります。
- **CAD、3D、画像、コード**には、書き出し先に応じて、ページの形状、ピクセル、またはページを描くコンポーネントが渡されます。

> [!NOTE]
> どれが起きたかは `reverse` が警告で伝えます。たとえば「original document semantics are not reconstructed」です。編集できる文書ができたかのように伝えず、この警告をそのまま伝えてください。

## この図の描き方 {#diagrams}

図は draw.io のファイルを docsvg 自身で変換したものです。`scripts/make-diagrams.py` がレイアウトと英語・日本語・中国語のラベルを持ち、`docs/diagrams/*.drawio` を書き出して、それぞれを `site/assets/diagrams/` に変換します。

```bash
cargo build --release
python3 scripts/make-diagrams.py
python3 scripts/make-diagrams.py --check
```

`site/assets/diagrams/manifest.json` には、docsvg のバージョンと、すべてのソースと SVG の SHA-256 が記録されています。`--check` は docsvg がなくても動き、ソースがスクリプトと合わなくなったときや、SVG がソースと合わなくなったときに失敗します。`tests/test_site.py` がこれを実行します。サイトのビルドは SVG にリンクするだけなので、どのマシンでも同じ結果になります。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **図の SVG を手で編集しない。** レイアウトは `scripts/make-diagrams.py` で変えて、もう一度実行してください。ソースと合わない SVG があると `--check` が失敗します。

> [!WARNING]
> **読み込み処理が作るのはページで、SVG ではない。** 読み込み処理の中で SVG のテキストを書くと、書き出し処理のエスケープ、数値の書式、毎回同じになる出力を通らなくなります。

> [!WARNING]
> **往復するには SVG にソースが必要。** 書き出すときに `--embed-drawio-source` を付けていないと、`reverse` は各ページを画像として置くことしかできません。

## 関連ページ {#related}

- [document-svg の内部](internals.md): リポジトリの地図、ページモデル、CI が実行するチェック。
- [モジュールの地図](modules.md): これらの箱の裏にある `src/` のすべてのエントリ。
- [フォーマットを追加する](contributing-format.md): 実際の読み込み処理を 1 つたどり、どの読み込み処理も守る上限を説明します。
- [document-svg の仕組み](concepts.md): 同じ処理の流れを、使う人の立場から説明します。
- [変換レポートの読み方](reports.md): `conversion.json` の中身を、フィールドごとに説明します。
