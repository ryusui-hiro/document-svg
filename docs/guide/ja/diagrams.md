# ダイアグラム

図のファイルは変換に向いています。図形は形を保ち、ラベルはテキストのまま残り、いくつかのフォーマットは編集できる図に戻せます。

図の中身はテキストか XML です。このガイドでは、draw.io、BPMN、テキストで書く図の言語を扱います。

![サンプルの draw.io フローチャートを SVG に変換したもの](https://ryusui-hiro.github.io/document-svg/assets/samples/drawio/page-0001.svg)

## 始める前に {#before}

- docsvg か、いずれかのパッケージがインストールされていること。[インストール](installation.md)を見てください。
- ライブラリの draw.io の図形を描画するには、使用許諾を得ているライブラリのステンシル XML。
- 例を試すには、`samples/source/` のファイルがあるリポジトリのチェックアウト。

## 簡単な例 {#quick}

```bash
docsvg samples/source/sample.drawio --output out/flow
docsvg samples/source/sample.bpmn --output out/process
```

図の各ページは出力フォルダの `page-NNNN.svg` になり、その横に `conversion.json` が置かれます。

## 対応する図のフォーマット {#formats}

| フォーマット | 拡張子 | 描画するもの | SVG から戻す |
|---|---|---|---|
| draw.io / diagrams.net | `.drawio`, `.dio`, `.xml` | ファイルのすべてのページ、図形、コネクタ、ラベル、図形ライブラリ | `.drawio`。ソースを埋め込んであれば編集できます |
| BPMN 2.0 | `.bpmn` | イベント、アクティビティ、ゲートウェイ、レーン、データ、注釈、各種のフローを図の座標どおりに | なし |
| CMMN, DMN | `.cmmn`, `.dmn` | ケースプラン。デシジョンテーブルは表として | なし |
| Graphviz | `.dot`, `.gv` | 階層的にレイアウトしたグラフ | `.dot` |
| Mermaid | `.mmd` | フローチャート、シーケンス図、クラス図、状態遷移図、ER 図、円グラフ | `.mmd` |
| PlantUML | `.puml` | シーケンス図とクラス図 | なし |
| D2, Excalidraw | `.d2`, `.excalidraw` | 図形と接続 | なし |
| Visio | `.vsdx`, `.vdx` | マスターから置いた図形、グループ、曲線、矢印付きのコネクタ、テキスト | なし |
| Visio（バイナリ） | `.vsd` | ファイルのヘッダー情報のみ | なし |
| グラフのファイル | `.graphml`, `.gexf`, `.gml` | ノードとエッジ | なし |

## draw.io {#drawio}

複数のページがある `.drawio` ファイルは、ページごとに 1 つの SVG になります（`page-0001.svg`、`page-0002.svg`、…）。各ページの名前は SVG の `<title>` に残ります。

```bash
docsvg architecture.drawio --output out/architecture
```

### 図形ライブラリ {#stencils}

ライブラリの図形（AWS、Azure、ネットワークのアイコン、自社のものなど）は、図の外で定義されています。ライブラリのステンシル XML を渡すと、その図形が描画されます。渡さないと、図形はそれぞれラベル付きの四角形になり、どのライブラリの図形かがレポートに書かれます。

```text
drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
```

```bash
docsvg samples/source/sample.drawio --output out/flow --stencils samples/source/sample-stencils.xml
```

`--stencils` にはファイルかフォルダを指定でき、何度でも付けられます。リポジトリにはベンダーのアイコンライブラリは入っていません。使用許諾を得ているものを使ってください。

### draw.io に戻す {#roundtrip}

`--embed-drawio-source` を付けると、各 SVG にそのページの図のコピーが入ります。SVG はふつうの画像として表示でき、draw.io（または `docsvg reverse`）で開くと、また編集できる図形になります。

```bash
docsvg samples/source/sample.drawio --output out/flow --embed-drawio-source
docsvg reverse out/flow --output flow-again.drawio
```

`reverse` は何をしたかを報告します。たとえば `3 page(s) were restored from the diagram source the SVG carries; they are editable shapes again` のようにです。ソースが埋め込まれていない SVG は、図の中の画像になります。その場合もレポートにそう書かれます。`--editable` を付けると、そのページを描かれた絵から draw.io の図形、ラベル、コネクタとして組み立て直します。元の図形の種類やスタイルはわからないので、あとで整える前提で使ってください（[詳しく](cli.md#reverse-editable)）。

図を SVG として Git リポジトリや Wiki に置いている場合に便利です。だれでも画像として見られ、直したい人は同じファイルを draw.io で開けます。

## BPMN {#bpmn}

BPMN ファイルは、ダイアグラム交換（BPMN DI）の部分から描画します。図形と経由点は、すべてモデリングツールが置いた位置に配置します。DI の座標がないファイルは、描画するレイアウトがないので拒否します。

```bash
docsvg samples/source/sample.bpmn --output out/process
```

シーケンスフロー、プール間のメッセージフロー、データオブジェクト、注釈、イベントが何を待つかを示す記号を描きます。ファイルに図形のない要素は省き、警告を出します。タスクの種類の記号とループの印は描きません。プロセスを実行することはありません。

変換した BPMN の図は、生成 AI モデルに渡す例としても使えます。[few-shot の例](ai.md#few-shot)を見てください。

## Graphviz、Mermaid、PlantUML {#text-diagrams}

これらのファイルは位置ではなく構造を記述しているので、docsvg 自身がレイアウトします。

```bash
docsvg samples/source/sample.dot --output out/graph
docsvg samples/source/sample.mmd --output out/flowchart
docsvg samples/source/sample.puml --output out/sequence
```

レイアウトは docsvg 独自のものです。Mermaid のフローチャートや Graphviz のグラフは、公式のツールと同じノードとエッジを表示しますが、同じ位置になるとは限りません。Mermaid のフローチャート、シーケンス図、円グラフは、その種類の図として描画されます。クラス図、状態遷移図、ER 図は箱と矢印で描画されます。クラスのメンバーとエンティティの属性は省かれ、関係はすべて普通の矢印になり、ラベルや多重度は矢印に文字で書かれます。省いたものはレポートに警告として出ます。YAML のフロントマター（`---` … `---`）も読み取り、その `title` がページのタイトルになります。`gantt`、`mindmap`、`gitGraph` などほかの種類は、間違った図を出す代わりに、種類の名前を示すエラーになります。

`reverse` は SVG から `.dot` と `.mmd` を書き出せます。docsvg が `.dot` や `.mmd` ファイルから書き出した SVG は、メタデータから正確に復元します。それ以外の SVG は、四角形、ラベル、線を探して推測で読み取ります。

## Visio {#visio}

`.vsdx` の図面は、ページごとに ShapeSheet から読み込みます。

- **マスター（ステンシルの図形）とスタイル**: ステンシルから置いた図形は、自分で設定していないセル、形状、テキストをマスターから受け継ぎます。Visio と同じ動きです。それでも決まらない線・塗り・文字の設定は、図形のスタイルシートから受け継ぎます。マスターがファイルに含まれていない図形は自分のセルだけで描き、レポートにその図形の名前を出します。
- **グループ**: メンバーの図形はグループの中に描かれ、グループと一緒に移動・回転します。
- **縮尺のある図面**: 1/4 インチ = 1 フィートの間取り図のように縮尺を設定したページは、用紙の大きさで描きます。線の太さ、矢印、文字も用紙上の大きさのままです。
- **曲線**: 円弧、楕円弧、楕円は正確な形のまま描きます。NURBS 曲線、スプライン、折れ線は、細かく取った点を結んで描きます。
- **コネクタ**: 経路のあるコネクタはその経路どおりに引き、両端に矢印を付けます。開いた矢印とよく使われる塗りつぶしの三角はそのまま描きます。それ以外の矢印は塗りつぶしの三角で描き、警告を出します。

- **線と文字**: 破線・点線の線種、線端の形、角の丸み、線と塗りの透明度を描きます。文字はフォント、大きさ、色、太字、斜体を保ち、文の途中で書式が変わる箇所もそのとおりに描きます。段落ごとの左・中央・右揃え、インデント、行間、段落前後の間隔、箇条書きの記号に従い、縦書き（`TextDirection`）は右の列から左へ上から下に読み、漢字・かなは正立、句読点や括弧は縦書き用の字形、英数字は横に倒して描きます。日本語・中国語の行は文字の間で折り返し、行頭の句読点・閉じ括弧や行末の開き括弧は避けます（禁則処理）。テキストブロックの上・中央・下の設定どおりに置き、テキストブロック自体の角度で回転させ、文字の背景色があればその上に描きます。コネクタのラベルはファイルが指定する文字の位置に、指定がなければコネクタの中ほどに置きます。
- **レイヤー**: 属するレイヤーがすべて非表示の図形は、Visio と同じく描きません。表示中のレイヤーに1つでも属する図形と、どのレイヤーにも属さない図形は描きます。レイヤーの印刷設定は使いません。
- **背景ページ**: ページの背景ページと、その背景ページ自身の背景を、奥のものから順にページの後ろへ描きます。背景ページは単独のページとしては出力しません。
- **グラデーションと影**: 線形と放射状のグラデーションは色の分岐点どおりに描き、図形と一緒に回るか、ページ上で向きを保つかも設定に従います。四角形とパスのグラデーションは、同じ点から広がる放射状として描きます。影は図形の下に、その色と透明度で、ページまたは図形自身のずらし幅で描きます。ぼかしのある影はぼかして描き、光彩は図形の周りに描きます。斜めの影と模様の影は、単純にずらした影として描きます。古い図面の塗りつぶしパターンも描きます。2〜24 は線の網掛け、25〜40 は背景色と前景色のあいだのグラデーションで、LibreOffice と同じ描き方です。
- **画像**: PNG、JPEG、GIF、BMP、WebP の画像は、図形が置いた位置に描きます。EMF と WMF の画像も PowerPoint と同じく SVG に変換して描きます。Excel の表などの埋め込みオブジェクトは、オブジェクトが保持しているプレビュー画像で描きます。Visio でもオブジェクトを開くまではこの画像が表示されます。オブジェクト本体は読み込まず、実行もしません。プレビューのないオブジェクトと変換できないメタファイルは描かず、それを含む図形をレポートに出します。

描かないもの: 面取り、反射、ぼかし（輪郭）などのテーマ効果。警告なしで省きます。網掛けは等間隔の線で描くため、Visio のドット模様とは細部が異なります。Visio 2003〜2010 の XML 図面（`.vdx`）も同じように読み込み、マスター、スタイルシート、文書の色表も使います。バイナリの `.vsd` は、ファイルのヘッダー情報だけを表示します。きちんと見るには `.vsdx` で保存し直してください。マクロは実行しません。

## ドキュメントの中の図 {#docs}

図と docsvg を組み合わせる方法をいくつか挙げます。

- **ソースを残し、SVG を公開する。** `.drawio` や `.bpmn` のファイルを CI で変換し、SVG をコミットするかデプロイします。両者を合わせておくワークフローは [CI と GitHub Actions](ci.md#sync) にあります。
- **小さくする。** `docsvg transform page-0001.svg --output diagram.svg --minify --precision 1 --remove-metadata` で、BPMN のサンプルは 7 KB から 4 KB になります。先に `--no-metadata` を付けて変換すると、もう少し小さくなります。
- **テーマに合わせて色を変えられるようにする。** `--monochrome currentColor` と `--responsive` を付けると、アイコンのように、ページの文字色と幅に合わせて変わる SVG になります。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **ライブラリの図形にはそのライブラリが必要。** `--stencils` を付けないと、ライブラリの draw.io の図形はラベル付きの四角形のプレースホルダーとして描画されます。[図形ライブラリ](#stencils)を見てください。

> [!WARNING]
> **BPMN には図の座標が必要。** BPMN DI の部分がない BPMN ファイルは、描画するレイアウトがないので拒否します。

> [!WARNING]
> **Mermaid の図には、その種類の図として描画されないものがある。** 描画できるのはフローチャートとシーケンス図だけです。`pie` などほかの種類では警告が出ないので、結果を目で確認してください。

> [!WARNING]
> **テキストで書く図は docsvg 独自のレイアウトになる。** Graphviz、Mermaid、PlantUML は公式のツールと同じノードとエッジを表示しますが、同じ位置になるとは限りません。

> [!WARNING]
> **編集できる図に戻るのは、ソースを持つ SVG だけ。** `reverse … .drawio` が図形を復元するのは、`--embed-drawio-source` を付けて作った SVG だけです。それ以外の SVG は画像になります。

## 関連ページ {#related}

- [CI と GitHub Actions](ci.md#sync): CI で図を描き直し、古い図があれば失敗させます。
- [AI プロンプト向けの SVG](ai.md#few-shot): 変換した BPMN の図を few-shot の例として使います。
- [コマンドライン](cli.md#reverse): SVG を draw.io、Graphviz などのフォーマットに書き戻します。
- [対応フォーマット](https://ryusui-hiro.github.io/document-svg/formats.html): すべての図のフォーマットとその評価。
