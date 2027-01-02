# 機能の一覧

document-svg はファイルを読み込み、各ページを SVG 画像として描画します。

このページでは、何を入力でき、何が出力され、それを使って何を作れるかをまとめます。自分の作業に合うかどうかを数分で判断できます。

## 早見表 {#glance}

| 手元にあるもの | 得られるもの | よくある使い道 |
|---|---|---|
| PDF、Word、Excel、PowerPoint のファイル | ページ、スライド、シートごとに 1 つの SVG と、レポート | Web アプリでのプレビュー、文書のレビュー、保管 |
| 図（draw.io、BPMN、Graphviz、Mermaid、Visio） | 図の SVG。テキストはテキストのまま残ります | ドキュメント、Wiki、AI プロンプト |
| CAD、PCB、3D、メッシュのファイル | 図面やワイヤーフレームの表示 | CAD ソフトを持っていない人向けのプレビュー |
| データファイル（CSV、YAML、JSON、Jupyter、ゲノミクス、GIS） | 読みやすい表、ツリー、地図 | レビューとレポート |
| 画像（PNG、JPEG、TIFF、スキャン） | 濃淡を残したベクターの輪郭線 | ロゴ、線画、拡大して見たいスキャン |
| SVG のページ | PowerPoint、Word、Excel、PDF、draw.io、CAD、PNG など | それらのアプリを使う人に結果を戻す |

処理はすべて手元のマシンか自分のサーバーで動きます。アップロードは一切なく、アカウントも不要です。

## 読み込めるフォーマット {#formats}

269 のフォーマットを、577 の拡張子で判別します。7 つのグループに分かれます。

| グループ | フォーマット数 | 例 |
|---|---|---|
| Office と文書 | 55 | `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.doc`, `.ppt`, `.odt`, `.rtf`, `.epub`, `.eml`, `.msg`, `.html`, `.md` |
| 図 | 14 | `.drawio`, `.bpmn`, `.cmmn`, `.dot`, `.mmd`, `.puml`, `.d2`, `.excalidraw`, `.vsdx`, `.graphml` |
| CAD、CAM、3D | 40 | `.dxf`, `.dwg`, `.step`, `.iges`, `.ifc`, `.stl`, `.3mf`, `.gltf`, `.gbr`, `.kicad_pcb`, `.gcode` |
| シミュレーションと CAE | 20 | `.vtk`, `.msh`, `.su2`, `.inp`, `.bdf`, `.k`、OpenFOAM のケース |
| データと数式 | 131 | `.csv`, `.yaml`, `.toml`, `.ipynb`, `.sqlite`, `.geojson`, `.gpkg`, `.vcf`, `.fasta`, `.tex`、MathML |
| ラスター画像 | 8 | `.png`, `.jpg`, `.tif`, `.jp2`, `.dcm`（DICOM）、Netpbm |
| Windows メタファイル | 1 | `.emf` |

よく使われるグループには、それぞれ詳しいガイドがあります。[PDF と Office 文書](office.md)、[ダイアグラム](diagrams.md)、[CAD、PCB、3D](cad.md) です。

すべてを一覧にするには `docsvg formats` を、1 つのフォーマットの注意点を見るには `docsvg formats pdf --details` を実行します。[フォーマットの一覧](https://ryusui-hiro.github.io/document-svg/formats.html)にも同じ情報があり、検索もできます。

各フォーマットには、結果が元のファイルにどれだけ近いかを示す評価があります。

| 評価 | 意味 | 例 |
|---|---|---|
| A 描画 | ファイル自体の図形とテキストから描画します | PDF、OOXML、draw.io、DXF、STEP |
| B トレース | 画像をベクターの輪郭線に変換します | PNG、JPEG、Netpbm |
| C 再構築 | もっと単純な構造から組み立て直すので、レイアウトは近似になります | `.doc`, `.ppt` |
| D 概要のみ | 名前、件数、ヘッダーの情報だけで、中身は表示しません | `.idml`、`.accdb`、`.3dm`、R12 より新しい `.dwg` |

## 出力されるもの {#output}

入力ごとに 1 つのフォルダができます。

```text
out/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

- **それだけで完結した SVG。** 画像やグラデーションはファイルの中に入っています。テキストには一般的なフォントファミリー名を指定します。SVG にはスクリプト、イベントハンドラー、外部参照が含まれないので、そのまま表示しても安全です。
- **テキストはテキストのまま。** 検索や選択ができ、スクリーンリーダーでも読めます（PDF と Word ファイルの埋め込みフォントのテキストは `--outline-embedded-pdf-text` で図形として描画することもできます）。
- **ごまかさないレポート。** `conversion.json` には、近似したものや省いたものがページごとに記録されます。詳しくは[変換レポートの読み方](reports.md)を見てください。
- **毎回同じ出力。** 入力、オプション、バージョンが同じなら、出力はバイト単位で同じになります。そのため Git で差分を取りやすくなります。
- **必要ならファイルを小さく。** `--svgz` を付けると gzip で圧縮したページを書き出し、`--no-metadata` を付けると来歴のブロックを入れません。

## 元のフォーマットに戻す {#reverse}

`docsvg reverse` は、SVG のページを別のファイルにまとめます。出力ファイル名でフォーマットが決まります。

| 出力 | フォーマット |
|---|---|
| Office | `.pptx`, `.docx`, `.xlsx`（テンプレートやマクロ有効の形式も含む）、`.pdf` |
| 図 | `.drawio`, `.dot`, `.mmd` |
| CAD と 3D | `.dxf`, `.step`, `.iges`, `.stl`, `.obj`, `.ply`, `.3mf`, `.gcode`、Gerber、HP-GL、Excellon |
| シミュレーション | `.msh`, `.vtk` |
| データ | `.csv`, `.md`, `.html`, `.tex`、グラフの JSON |
| 画像とコード | `.png`, `.jpg`, `.webp`, `.gif`, `.bmp`、React、Vue、Svelte、データ URI |

Office のファイルでは、各ページが 1 枚のベクター画像になります。元のテキストボックス、表、数式は組み立て直しません。`--embed-drawio-source` を付けて変換した draw.io の図は、編集できる図形として戻ります。`--editable` を付けると、PowerPoint、Word、Excel、draw.io の出力を、描かれた絵から図形、テキスト、段落、セル、コネクタとして組み立て直し、画像のまま残ったものを一覧にします（[詳しく](cli.md#reverse-editable)）。

## SVG を整える {#transform}

`docsvg transform` は、docsvg の出力に限らず、どんな SVG にも使えます。

| オプション | 効果 |
|---|---|
| `--minify` | コメントと空白を取り除きます |
| `--precision N` | 座標を小数点以下 N 桁に丸めます |
| `--remove-metadata` | `<metadata>`、`<desc>`、`data-*` を取り除きます |
| `--monochrome "#111827"` | すべての塗りと線を 1 色にします |
| `--responsive` | 固定サイズを外し、CSS で拡大縮小できるようにします |
| `--clean-paths`, `--strip-empty-groups` | 何も描かないパスセグメントと空のグループを取り除きます |

出力ファイル名が `.svgz` で終わると圧縮して書き出します。`.svgz` の入力もそのまま読み込めます。

## 画像をベクターに {#tracing}

PNG、JPEG、TIFF などの画像は、いくつかの灰色の階調を持つ滑らかな輪郭線にトレースします（`--raster-tones`、1〜16、デフォルト 8）。スキャンや線画を拡大してもぼやけません。詳しくは[画像を SVG に](images.md)を見てください。

## 使える場所 {#where}

| 場所 | 方法 | ガイド |
|---|---|---|
| ターミナルとスクリプト | `docsvg` コマンド | [コマンドライン](cli.md) |
| Python のアプリ、ノートブック、API | `pip install document-svg` | [Python](python.md) |
| Node.js、Electron、ビルドツール | `npm install document-svg` | [Node.js](node.md) |
| Rust のプログラム | `cargo add document-svg` | [Rust](rust.md) |
| サーバーなしの Web ページ | WebAssembly のビューア | [Web ページ](web.md) |
| プルリクエストと CI | GitHub Action | [CI](ci.md) |
| 生成 AI へのプロンプト | 変換したページをテキストの例として渡す | [AI プロンプト](ai.md) |

## 実行環境にできることを尋ねる {#runtime-capabilities}

document-svg を呼び出すどの環境も、自分が対応している内容を答えられます。プログラムは試す前に選べます。答えはどこでも同じ表で、キーの書き方だけがその言語に合わせてあります。

| 場所 | 尋ね方 |
|---|---|
| ターミナル | `docsvg capabilities`（要約）または `docsvg capabilities --json`。`--runtime node`、`python`、`wasm`、`mcp` で別の環境の表を出します |
| AI エージェント | `docsvg mcp` の `capabilities` ツール |
| Python | `document_svg.capabilities()` |
| Node.js | `capabilities()` |
| Rust | `document_svg::capabilities(Runtime::Native)` |
| ブラウザ | WebAssembly モジュールの `capabilities()` |

表には操作、入力と出力のフォーマット、上限、エラーコードが並びます。各項目は 5 段階のどれかです。**supported**（対応）、**approximate**（動くが結果は推定で、どこが違うかは理由に書かれる）、**optional**（デフォルトで無効のオプションで使える）、**unsupported**（理由と、対応している環境が書かれる）、**unverified**（未確認。非対応として扱う）。入力フォーマットごとに、変換できるか、テキストに位置が付くか、元のアプリケーションの構造が残るかを分けて示します。出力フォーマットごとに、結果が画像になるか、編集できる図形にできるかを示します。

環境によって違う点があります。

- **メモリから。** Node.js、Python、Rust、ブラウザは、PDF、Word、Excel、PowerPoint、Flat OPC を一時ファイルなしでバイト列から変換します（`convertBytes`、`convert_bytes`、`convert_document`）。ほかのフォーマットはパスが必要で、メモリから渡すと `unsupported_input` のコードで断ります。
- **テキストの位置。** `textSpans` または `text_spans` で頼みます。メモリからの変換では変換器が出した位置、`preview` では完成した SVG から推定した位置です。どちらかは結果の `provenance` に書かれます。
- **ブラウザ。** WebAssembly 版はメモリからの変換だけを行い、SVG の検査、描画、比較、プロンプトの作成、メディアの再生、ライブラリの参照、製作用の部品の作成、ロボットの地図の書き出し、図面への観測の結び付けはできません。表ではこれらを unsupported とし、できる環境を示します。
- **検査とプロンプト。** Node.js の `checkSvg`、`renderSvg`、`svgSimilarity`、`prompt` と、Python の `check_svg`、`render_svg`、`svg_similarity`、`prompt` は、`docsvg check`、`render`、`similarity`、`prompt` と同じ結果を値として返します。

エラーは型を変えずに、どの環境でも同じ安定したコード（`unsupported_input`、`limit_exceeded` など）を持ちます。テキストの位置やプロンプトのページのような付加的なデータが上限で途中までになったときは、失敗にせず `partial` で知らせます。スキーマは `schemas/sdk-capabilities.schema.json`、すべての環境のテストが確かめる約束は `tests/fixtures/sdk-capabilities/contract.json` です。

## できないこと {#limits}

- ファイルの中身は何も実行しません。マクロ、スクリプト、フォームの動作、リンクは動きません。
- 何も取得しません。外部の画像、フォント、インクルードは警告を出して省きます。
- 文書を編集したり、Office の構造を組み立て直して戻したりはしません。
- レイアウトはファイル自体の図形に従いますが、すべての機能がピクセル単位で一致するわけではありません。違う箇所はレポートに記録されます。
- サイズとページ数の上限を超えたファイルは断ります。メモリの上限ではないので、信用できないファイルを扱うプロセスにはメモリの上限をかけてください。デフォルトでは入力 512 MiB、展開後のパートごとに 128 MiB、10,000 ページです。詳しくは[安全性と上限](https://ryusui-hiro.github.io/document-svg/safety.html)を見てください。

## 関連ページ {#related}

- [インストール](installation.md): 呼び出す場所に合ったパッケージをインストールします。
- [クイックスタート](quickstart.md): 5 分で最初のファイルを変換します。
- [対応フォーマット](https://ryusui-hiro.github.io/document-svg/formats.html): すべてのフォーマットとその評価。検索もできます。
- [document-svg の仕組み](concepts.md): 変換で何が保たれ、何が近似されるか。
