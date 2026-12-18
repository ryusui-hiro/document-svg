# AI プロンプト向けの SVG

docsvg はファイルのページを、言語モデルがテキストとして読んで真似できる SVG に変えます。

SVG はテキストです。言語モデルは SVG を読み、引用し、比較し、書けます。そのため docsvg は、人が使うファイル（スライド、スプレッドシート、CAD 図面、図、スキャン画像）と、それらを開けないモデルとの橋渡しになります。ファイルを変換すれば、そのページはモデルが理解できるテキストになります。各図形の位置、色、書かれている文字も含まれます。

このガイドでは、トークンの予算内でモデルに文書を読ませる方法、変換した SVG を **few-shot の例** にしてモデルに自分たちのスタイルで新しい図を描かせる方法、モデルが書いたものを確認する方法、そしてこれらをすべて Claude Code、Codex、GitHub Copilot などのエージェントに docsvg の MCP サーバー経由で任せる方法を紹介します。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を見てください。
- プロンプトを送るモデル。例は現在のどのモデルでも動きます。
- few-shot の例を試すには、`samples/few-shot/` があるリポジトリのチェックアウト。

## SVG をプロンプトに入る大きさにする {#shrink}

変換したページには、メタデータと小数点以下 5 桁の座標が入っています。モデルに不要なものを取り除きます。

```bash
docsvg process.bpmn --output out/process --no-metadata
docsvg transform out/process/page-0001.svg --output process.svg --minify --precision 1 --remove-metadata
```

下のプロセス図では、これで約 12 KB が 9 KB になり、図 1 つあたり約 2,500〜3,500 トークンになります。例 2 つと依頼文は、現在のどのモデルのコンテキストにも余裕を持って収まります。

| オプション | プロンプトでの効果 |
|---|---|
| `--precision 1` | 小数点以下 1 桁でも、モデルが図形を配置するには十分細かい精度です。 |
| `--remove-metadata` | `<metadata>`、`<desc>`、`data-*` 属性を取り除きます。 |
| `--minify` | コメントとインデントを取り除きます。 |
| `--monochrome` | 色が重要でないときだけ使います。例が短くなり、見た目もそろいます。 |

## SVG がモデルに渡せるもの、渡せないもの {#why}

- **正確な文字と、ページ上の位置。** ラベルは座標付きのテキストのまま残ります。モデルは OCR で文字を推測せずに、数値を引用し、表の列を見分け、「3 ページのどこにあったか」を答えられます。
- **さまざまな元ファイルが同じ形式になる。** PowerPoint のスライド、draw.io の図、BPMN のプロセス、DXF の平面図が、どれも同じ種類の SVG になります。プロンプトもエージェントのツールも 1 つで済みます。
- **まねできるスタイル。** 色、線の太さ、フォント、角の丸み、矢印が書き出されているので、2〜3 個の例でモデルに社内のスタイルを正確に教えられます。
- **確認できる出力。** モデルが返すのも SVG です。docsvg で確認し、描画し、PowerPoint や draw.io にまとめられます。
- **画像の代わりにはならない。** 研究のベンチマークでは、長い SVG について「どう見えるか」を問うと、同じ図を画像で見せたときより正答率が下がり、SVG が長いほど下がります（[VGBench](https://arxiv.org/abs/2407.10972)、[SVGenius](https://arxiv.org/abs/2506.03139)）。まずテキストを送り、構造が必要なら SVG を、見た目が問題なら PNG も添えてください。

## ユースケース {#use-cases}

| やりたいこと | モデルに送るもの | 使うもの |
|---|---|---|
| 60 枚のスライドや長い報告書について質問し、答えのページと位置も知る | ページごとの位置付きテキストを、トークン予算の範囲で | `docsvg prompt deck.pptx --mode text --max-tokens 30000` |
| スプレッドシートや契約書の 2 つの版を比べる | 両方のテキストを並べて | `docsvg prompt v1.xlsx --mode text` と v2 の同じもの |
| グラフ、平面図、図について質問する | そのページだけ、テキストと SVG を。色や形が問題なら PNG も | `docsvg prompt report.pdf --pages 7 --mode both` |
| 社内のスタイルで新しい図を描かせる | 変換した図 2〜3 個を例として | [few-shot の例](#few-shot) |
| 既存の図のラベルを変える、手順を足す | 図の SVG と変更内容。局所的な編集はモデルが最も得意とする作業です | `docsvg prompt flow.drawio --mode svg` のあと `docsvg check` |
| モデルの SVG が使えるか確かめる | 回答を確認・描画し、その結果をモデルに返す | `docsvg check answer.svg --png answer.png` |
| 動きと音をコードで持つ SVG（Qwen-SVG 形式）を読む・確かめる・見せる | 文字・図・media の要約1行。音声の係数は省く | [コードとしてのメディア](#code-media) |
| 絵からなぞった図を直す、または頼んだ部品だけを編集させる | 絵と比べた点数と、id ごとの変更 | [確かめて直す](#feedback) |
| これらをリポジトリでエージェントに任せる | 手作業なし。エージェントが docsvg のツールを呼ぶ | [エージェント](#assistants) |

リポジトリのサンプルを `docsvg prompt` で測ったときの量です（トークンは文字数 ÷ 3 の推定値）。

| サンプル（各 2 ページ） | `--mode text` | `--mode svg` | `--mode both` |
|---|---|---|---|
| 表のある PDF | 約 260 | 約 2,900 | 約 3,100 |
| グラフのある PowerPoint | 約 470 | 約 2,600 | 約 3,000 |
| 書式付きの Word 文書 | 約 1,700 | 約 23,500 | 約 25,200 |

ここではテキストが SVG の 5〜14 分の 1 で済むので、`--mode text` から始めます。ページ画像は大きさで決まる一定の量です（Claude では標準の画像で最大約 1,600 トークン。[Vision](https://platform.claude.com/docs/en/build-with-claude/vision) を参照）。ただし文字は正確に渡されず、画素から読み取られます。

## 例: few-shot でプロセス図を描かせる {#few-shot}

リポジトリの [`samples/few-shot/`](../../../samples/few-shot/) フォルダに、再現できる完全な例があります。

1. 2 つのプロセス図を、業務プロセスの標準的な表記法である BPMN で書きます。[受注処理](../../../samples/source/sample.bpmn)と[請求書の承認](../../../samples/few-shot/source/invoice-approval.bpmn)です。
2. docsvg でそれぞれを SVG に変換し、上と同じ方法で縮小します。どちらも同じ社内スタイルで出力されます。開始イベントは緑、タスクは青の角丸、ゲートウェイは黄、終了イベントは赤、コネクタはスレートグレーです。
3. 2 つの SVG を例として[プロンプト](../../../samples/few-shot/prompt.md)に入れます。それぞれの前には、プロセスを説明する 1 文を置きます。プロンプトの最後には、BPMN ファイルのない 3 つ目のプロセス「*返品処理*」の説明を書きます。
4. モデル（Claude）が新しい SVG で答えます。[`return-handling.svg`](../../../samples/few-shot/response/return-handling.svg) です。

| 例 1（docsvg で作成） | 例 2（docsvg で作成） | 回答（モデルが作成） |
|---|---|---|
| ![受注処理](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/order-fulfillment.svg) | ![請求書の承認](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/invoice-approval.svg) | ![返品処理](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/return-handling.svg) |

回答は、例と同じページ、図形、色、フォント、矢印を使っています。どれも指示していません。スタイルは例が伝えました。構造は新しいものです。ステップは 2 つではなく 4 つで、却下された品物は右側を回って、終了イベントのラベルと交差せずにそこへ到達しています。

プロンプトは次のような形です。

```text
System: You draw business process diagrams as SVG in our house style. Use the same page size,
shapes, colours, stroke widths, fonts and arrowheads as the examples. Answer with one complete
SVG document and nothing else.

User: Draw the order fulfillment process. An order is received and validated. ...
Assistant: <svg ...>…</svg>

User: Draw the invoice approval process. An invoice is received and checked. ...
Assistant: <svg ...>…</svg>

User: Draw the return handling process. A return is requested, then the item is received and
inspected. A gateway asks "Item OK?": yes refunds the customer, no sends the item back. Both end
at "Closed".
```

`python3 scripts/make_samples.py` は、BPMN ファイルから例とプロンプトを作り直し、回答が解析でき、描画できることを確認します。

### few-shot で SVG を使うときのコツ {#tips}

- **同じスタイルの例を 2〜3 個** 用意するほうが、長い例 1 つより多くを伝えられます。回答に使ってほしい図形を含む例を選んでください。
- **各例を 1〜2 文で説明します。** 依頼で使うのと同じ言葉を使ってください。モデルは言葉と図形の対応を学びます。
- **ページを固定します。** すべての例で `viewBox` とページサイズをそろえると、モデルは縮尺を保ちます。
- **縮小しても ID は残します。** `bpmn-shape-Validate_Order` のような ID は、各要素が何かをモデルに伝えます。`--remove-metadata` は ID を残します。
- **SVG だけを返すよう依頼し**、使う前に確認します（次の節）。

スライドでは、会社のスライドを SVG に変換して見本にするか、スライドを外に出せないときはそこから読み出した色とフォントだけを渡せます。`docsvg compose deck` はページごとの見本、ひな形のページ、データの項目をモデルに渡し、数値はモデルからではなくデータから取ります。[稟議スライド](approval-decks.md)を参照。

## モデルが書いたものを確認する {#check}

生成された SVG の失敗はだいたい決まっています。箱より長いラベル、重なったラベル、ページの外に置かれた図形、解析できないマークアップ、ときにはスクリプトです。`docsvg check` はこれらを見つけ、結果を描画します。

```bash
docsvg check answer.svg --png answer.png
```

```text
answer.svg: text-overflow: text at (390, 253) runs about 30 units past the edge of its box [Send item back]
```

終了コードは、何も見つからなければ 0、指摘があれば 1、読めない・描けないファイルがあれば 2 です。文字の幅はフォントサイズからの推定なので、指摘は「見るべき場所」です。判断は PNG を開いて行ってください。次の繰り返しがうまくいきます。

1. モデルが SVG を書く。
2. `docsvg check answer.svg --png answer.png --json` を実行する。
3. 指摘と PNG をモデルに返し、画像で確かめられたものだけ直させる。
4. 最大 3 回まで繰り返す。

`<use>` は実際に描かれる場所で確かめます。参照先の図形・グループ・symbol・入れ子の `<svg>` を、その要素自身の座標に use の `x` と `y` を足した位置に、use と祖先の変換をかけて置きます。ファイルにない id を指す use や、たどると自分に戻る use は何も描かないので `broken-reference` として報告します。別ファイルを指す use は `external-reference` で、取りには行きません。

属性または `style` の `display="none"` で隠した部分は描かれないので、重なり・はみ出し・ページ外の判定から外します。中のスクリプト・リンク・マークアップは引き続き確かめます。スタイルシートが `display` を指定しているときの `display` 属性、スタイルシートに `!important` があるときのインラインスタイル、アニメーションで変わる `display` は、隠しているとはみなしません。

動くファイルで重なって描かれた 2 行を許すのは、その `<text>` 要素自身（またはそれを囲むグループ）の SMIL・CSS アニメーションによる表示時間が重ならないときだけです。一方が終わると同時に次が始まるのは重なりではありません。時間指定のない行、しばらく同時に表示される行、たどれない時間指定（イベントや別のアニメーションの終了を `begin` にしたもの、`min`・`max`、スプライン、適用できない CSS セレクター）の行は報告します。字幕は文字列ではなく要素で区別し、スクリプトは実行しません。

できたものは次のように渡します。

```bash
docsvg reverse answer.svg --output answer.pptx    # PowerPoint を使う人へ
docsvg reverse answer.svg --output answer.drawio  # draw.io で編集を続ける
```

モデルが書いた SVG を人に見せるときは、自分で書いていない SVG と同じく `<img>` を通してだけ表示してください（[理由](web.md#safety)）。

## モデルに文書を読ませる {#read}

`docsvg prompt` はファイルを変換し、そのページをプロンプトに入れられる形で書き出します。

```bash
docsvg prompt q3-review.pptx --mode text --max-tokens 20000 > pages.txt
```

```text
<document source="q3-review.pptx" format="pptx" pages="2">
<page number="2" width="720" height="405">
<text>
(36, 58) Q3 at a glance: record quarter, margin up
(48, 101) REVENUE
(213, 101) YOY GROWTH
(48, 130.8) $48.2M
(213, 130.8) +32.4%
…
</text>
</page>
</document>
```

- 各行は `(x, y) テキスト` で、ページ単位、原点は左上、読む順に並びます。位置があるので、モデルは表の列や見出しを取り違えず、答えがどこから来たかを示せます。
- `--mode both` はテキストのあとにページを縮小した SVG を加え、`--mode svg` は SVG だけを送ります。図が重要なページに使ってください。
- `--pages 1,3-5` でページを選びます。`--max-tokens N` は推定が N を超える前に止め、収まらないページは `<omitted>` タグに書きます。ページが途中で切られることはありません。
- `--format markdown` や `--format json` は、同じページを別のプロンプト形式や自分のコード向けに書き出します。
- 入力には、docsvg が変換できるファイル、ページのフォルダー、ライブラリのエントリのフォルダー（`docsvg library path ID`）、1 つの SVG を使えます。変換の警告は先頭の `<warnings>` タグに入ります。ページが近似であることをモデルに伝えてください。文書全体の警告のあとに、送るページの警告がページ番号付き（`Page 3: …`。指定した順に、各ページ 1 回）で続きます。送らないページの警告は入らず、警告も `--max-tokens` の見積もりに含まれます。

Python では `preview()` と `transform()` で同じものを組み立てられます。

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
```

### 根拠つきで答えさせる {#grounded}

答えを信じるのではなく文書と照合するには、位置つきの主張で答えさせ、「文書に記載なし」も答えとして許します。

```bash
docsvg prompt estimate.pdf --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
次のページだけを根拠に答え、スキーマに合う JSON を返してください。
答えを主張に分け、各主張に示されたとおりのページ番号を付け、ページの文言を
そのまま quote.exact に写してください。文言が表のセルにあるときは outline の
要素 id も付けます。ページに答えがなければ、answerStatus を "not_in_document" にして
主張を空にしてください。
```

そのあと `docsvg annotate verify-answer answer.json --input estimate.pdf`（または読み取り専用の `verify_answer` ツール）が引用をすべて引き、そこにないものを落とします。[根拠つき回答の検証](grounded-answers.md)を見てください。`supported` は引用した文言がその位置にあるという意味で、主張が正しいという意味ではありません。

2 つのモデルの回答や注釈を並べて見るには、`docsvg annotate compare a.json b.json --input estimate.pdf`（または読み取り専用の `compare_annotations` ツール）が位置で対応を取り、食い違ったところと片方だけが言っているところだけを示します。多数決では決めません。[モデル間の注釈の突き合わせ](model-comparison.md)を見てください。

会議の録画で資料に出た指摘には、`docsvg annotate import-remarks --schema` が出力する形で動画を読むモデルに指摘の候補を返させ、`docsvg annotate import-remarks remarks.json --frames frames.json --input deck.pptx` で取り込みます。指摘ごとのページは録画のフレームと各ページを比べて、位置は引用で決め、決まらないものは理由を付けて残します。モデルのページ番号は照らし合わせるだけで、注釈はすべて確認が要ります。[会議録画の指摘を注釈にする](meeting-remarks.md)を参照。

巡回で撮った計器には、`docsvg binding video-question binding.json --recording round.mp4` が動画を読むモデルへの問い（タグと単位だけで、正常範囲は渡さない）を書き、`docsvg binding import-video` がその答えを `docsvg binding evaluate` の観測にします。値はすべて推定（inferred）、根拠は録画の SHA-256 と秒で、音はメモとして残します。[点検動画からの読み取り](bindings.md#video)を参照。

## エージェント: Claude Code、Codex、GitHub Copilot {#assistants}

`docsvg mcp` は [Model Context Protocol](https://modelcontextprotocol.io/) のサーバーです。接続したエージェントは次のツールを使えます。

| ツール | エージェントがすること |
|---|---|
| `library_search` | 変換済みの文書をタイトル、タグ、ファイル名で探す |
| `convert_document` | ファイルを[ライブラリ](library.md)に変換する。すでにあれば再利用する |
| `read_pages` | ページを位置付きのテキストとして、または SVG 付きで、トークン予算の範囲で読む |
| `check_svg` | 自分が書いた SVG を `docsvg check` と同じく確認する |
| `render_svg` | SVG を PNG 画像として描き、それを見る |
| `compose_visual` | [ビジュアル仕様](compose.md)から図を SVG、PNG、PDF、PPTX に描き、それぞれで編集できるまま残ったものを報告する |
| `workspace_render`、`workspace_query`、`workspace_apply` | シーンを見て、正確に計測し、読んだ revision の上で変更する。上書きせず競合を返す：[視覚ワークスペース](workspace.md)を参照 |
| `render_template` | [制作テンプレート](templates.md)に CSV か JSON の行を流し込んで全レコードを各チャネルのサイズで描き、各出力で欠けたものと編集できるまま残ったものをマニフェストに書く |
| `condition_export`、`condition_composite` | SVG のレイアウトを画像生成モデル向けの輪郭・マスク・ID マスク画像にし、生成結果に保護した文字とロゴを戻す。[レイアウトを画像生成の条件にする](conditions.md)を参照 |
| `read_motion_video` | 動く SVG を、秒・fps・サイズ・切り出しをモデルが選ぶ動画として読ませます。フレーム、区間の音、記録を返し、時刻付きの指摘を注釈にします。読み取り専用です。[SVG のモーションを動画としてモデルに見せる](video-read.md)を見てください |
| `layered_asset` | レイヤーに分けた画像を検査・プレビュー・編集・部品の取り出し・書き出しし、画像のまま残るレイヤーを報告する。[画像から作るレイヤー素材](layered.md)を参照 |
| `fabricate_profile` | SVG や DXF の輪郭から貫通穴のある板を実寸で作り、ファイルを読み戻して確かめる。[製作](fabrication.md)を見てください |
| `simtest` | シミュレーションテスト契約を実行前に検査し、内蔵の疑似運動学アダプターで実行するか記録済みトレースを判定する（読み取りのみ）。[図面からのシミュレーションテスト](simtest.md)を見てください |
| `counterexample` | 反例生成の仕様を検査するか、ケースをメモリ上で生成し内蔵の疑似アダプターで判定する（読み取りのみ）。[図面からの反例生成](counterexample.md)を見てください |
| `firmware_trace` | 1 回の実行の SVG 要素・動作ログ・ファームウェア命令トレースを結び、要素・作業・時刻・コードの問い合わせに答える（読み取りのみ）。別の図面 revision やビルドは拒否：[図面の要素とファームウェアのトレース](firmware-trace.md)を参照 |
| `kernel_eval` | kernel 評価の計画を実行する、2 つの kernel を比べる、外部計測トレースを取り込む (メモリ上のみ、読み取りのみ)。[kernel の品質とコスト](kernel-eval.md)を見てください |
| `validate_action_sketch` | カメラ画像に描いたアクションスケッチを検査し、編集したオーバーレイ SVG をパッチとして読み戻し、方策に渡すものを示す（読み取りのみ。モデルは実行しない）：[ロボット方策向けのアクションスケッチ](action-sketches.md)を参照 |
| `spatial_map` | 校正した SVG や DXF の平面図から Nav2 の占有格子地図、進入禁止マスク、ゾーンのファイルを作って読み戻す。校正がなければ作りません。[平面図からロボットの地図へ](spatial.md)を見てください |
| `plan_work` | SVG から、校正済みの 2 軸の機械で描画と撮影をする作業を計画し、機械と照らし合わせて検査する。送信も書き込みもしない。[作業計画](work-plans.md)を見てください |
| `capabilities` | サーバーや別の実行環境にできることと、できないことの理由を一覧する |
| `index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations`、`reanchor_annotations` | ページの部分を指し、モデルを使わずに注釈を確認する。[アンカーと注釈](annotations.md)を見てください |
| `verify_answer` | モデルの根拠つき回答を、文書上で主張ごとに照合し（引用したページ、文言、要素、矩形、数値）、そこにない根拠を落とす。読み取り専用。supported は引用が実在するという意味で、主張が正しいという意味ではない。[根拠つき回答の検証](grounded-answers.md)を見てください |
| `compare_annotations` | 複数のモデルのサイドカーや根拠つき回答を文書上の位置で対応させ、一致・食い違い・片方だけ・解決できない・別の版に分け、誰が何を言ったかを保つ。人のレビュー待ちに入れるのは食い違いと片方だけの指摘のみ。読み取り専用。[モデル間の注釈の突き合わせ](model-comparison.md)を見てください |
| `evaluate_bindings` | binding 文書が指す設備図の要素に記録済みの現場観測を表示し、古い・無い・読めない・単位が合わない・見つからない計測点を値と区別して、再観測要求を挙げる。[設備図に現場の観測を重ねる](bindings.md)を見てください |
| `read_session`、`validate_session` | アプリがビューアのまわりで持つセッションを読んで確かめ、書き込まずにコピーの上でコマンドを試す。[注釈セッション](sessions.md)を見てください |
| `web_page` | 文書の 1 ページからレスポンシブな Web ページを作り、構造と未解決の項目を `web.json` に残す |
| `validate_recipe`、`plan_recipe` | 点検レシピを確かめ、モデルを使わずにドライランで計画する。[点検レシピ](inspection-recipes.md)を見てください |
| `validate_work_card` | ロボット作業カードと、手順ごとの根拠が今の文書で見つかるかを確かめる。ロボットには何も送らない。[ロボット作業カード](work-cards.md)を見てください |

サーバーが読み書きするのは、起動したフォルダー（または `--root` で指定したフォルダー）とライブラリの中だけです。エージェントは毎回あなたに確認せずにツールを呼ぶので、その外のパスは拒否されます。エージェントごとの接続方法は[インストール](installation.md#assistants)にあります。

OpenAI Responses API を呼ぶアプリには、`docsvg mcp --transport responses` が同じツールを関数ツールとして提供し、呼び出しを手元で実行します。`--transport http` は `127.0.0.1` の Streamable HTTP でベアラートークン付きで提供します。この経路では、アプリがリクエストに入れたものが OpenAI に送られます。既定では読み取り専用のツールだけ、各結果の文字（`read_pages` は推定 20,000 トークン、橋渡しは出力 1 つにつき 100,000 トークンまで）で、画像と音声は送りません。出力ごとの推定トークン数、ページ、画像は先にアプリに報告します。標準入出力が既定のままです。[Responses API](responses-api.md) を見てください。

接続したら、たとえば次のように頼めます。

- 「`docs/specs/` の仕様書を読んで、レイテンシに触れている要件をページ番号付きで一覧にして」
- 「`q3-review.pptx` で地域別の売上を示しているのはどのスライドで、どの地域が最も伸びた？」
- 「`flow.drawio` をレビューの後に承認ステップを入れて描き直し、確認して画像を見せて」
- 「`diagrams/` のスタイルでデプロイ構成を SVG で描き、確認して PowerPoint にまとめて」

Claude Code のプラグインには `/document-svg:prompt` と `/document-svg:check` もあり、プラグインのスキルがどのコマンドをいつ使うかをエージェントに教えます。プラグインが従うルールは [AI エージェント](https://ryusui-hiro.github.io/document-svg/ai.html) のページに、言語モデル向けの要約は [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt) にあります。

## 動いて話す SVG: コードとしてのメディア {#code-media}

[Qwen-SVG](https://github.com/QwenLM/Qwen-SVG)（Qwen チーム、2026年12月）は、SVG をモデルの言語として使う考え方をさらに進め、1つの SVG ファイルに絵・動き・文字・音をすべて人が読めて直せるコードとして入れます。

| Qwen-SVG での役割 | 書き方 | docsvg がすること |
|---|---|---|
| CodeImage: 形と色 | `<path>`、`<linearGradient>`、部品ごとの `<g>` | 図形・グラデーション・名前付きグループを数え、描きます |
| CodeVideo: 動き | `<animateTransform>`、CSS の `@keyframes` | 何秒動くか、繰り返すかを示します |
| CodeLanguage: 文字 | 字幕は `<text>`、筆跡は `<path>` | 文字を位置つきで読みます。それぞれの文字が同時に表示されることのない字幕は重なりとして報告しません |
| CodeAudio: 音 | `<cosine at="9.536s" gainOffsetDb="-20" bins="50:-9"/>` の窓と `<band>` のノイズ。ファイル内のスクリプトが再生します | 窓の数と時間範囲を数え、属性を確かめ、プロンプトからは係数を省きます |

Qwen-SVG のリポジトリで公開されているのは論文と作例だけで、2026年12月時点でモデルの重み、実行コード、ライセンスはありません。docsvg はこうしたファイルを生成しません。モデルが書いたファイルの前後を受け持ちます。

```bash
docsvg check scene.svg --at 3.5 --png late.png
```

```text
scene.svg: media: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them; a PNG, PDF or Office copy is one still frame with no sound
scene.svg: caption-audio: the caption shown 2.5-4.8 s has no sound above -45 dBFS in the decoded audio: if it is dialogue, its sound is missing or out of step [Ships can find the harbour now.]
drew late.png as the frame at 3.5 s, without its scripts and audio
```

- **モデルに編集させる前に。** `docsvg prompt scene.svg --mode both` は、文字・図・`<media>` の1行をモデルに渡し、音声の係数を省きます。係数はファイルの大半を占めますが、テキストとして読んでも意味がありません。残すときは `--keep-audio` を付けます。
- **モデルが書いた後に。** `docsvg check` は、Qwen-SVG の技術レポートにある形で音声を読みます。`<audio profile="mdct-r16000-h512-q9-…" rate samples>` 要素、最大16フレームの `<g at gainDb>` のまとまり、`at` がホップの格子（16 kHz なら 32 ms）に乗り、`bins` が `52:-3,8,7` のような並び（開始ビンと、q9 では -9〜9 の係数が最大16個）になっている `<cosine at gainOffsetDb bins>` フレーム、そして `<band lo hi knots="時刻:dB …">` のノイズの包絡です。この形から外れたものは `audio-code` として報告します。要素の `transform` を上書きする CSS アニメーション、`transform-origin` がなくページの角を中心に回る回転、1つの要素で2つの transform アニメーションを動かすものは、それぞれ `animation-transform`、`animation-origin`、`animation-conflict` として報告します。`--png` は `--at` の秒（指定がなければ最初）のコマを描くので、モデルが自分の描いたものを確かめられます。
- **せりふを1行変えるとき。** 字幕の `<text>` と、その時間の音声の窓は一緒に変える必要があります。`docsvg prompt` は各字幕を表示される秒数とともに `<timeline>` に並べ、`docsvg check` はデコードした音がその時間に無音の字幕を `caption-audio` として報告します。モデルは字幕を書き換えられますが、係数を手で直して音を作ることはできません。その秒数の音声は作り直してください。
- **人に見せるとき。** 音はファイル内のスクリプトが必要なので、SVG を単独で開くか、サンドボックス化した `<iframe>` で開いたときだけ鳴ります。インラインでは使いません。`<img>` で見せると音も動きもない静止画になり、モデルが書いた SVG を見せる安全な方法です。
- **渡すとき。** `docsvg reverse` も PNG・PDF・Office への変換も、残るのは静止画1枚です。動きと音を残すなら SVG のまま渡してください。

同じコマンドは Qwen-SVG の出力に限らず、SMIL や CSS で動く SVG ならどれにも使えます。エージェント向けには、MCP ツールの `read_pages`（`keep_audio` 付き）、`check_svg`、`render_svg`（`at` 付き）、`play_media` が同じことをします。

静止 SVG に要素 ID と結び付いた動きを付け、アニメーション SVG や Lottie に書き出すには、[SVG 素材のモーション](motion.md)を参照してください。生成した画像を編集・書き出しできるレイヤーにするには、[画像から作るレイヤー素材](layered.md)を参照してください。

### ブラウザなしで再生する {#media-playback}

`docsvg media` は、ブラウザとファイル内のスクリプトがすることを、スクリプトを実行せずに行います。`<cosine>` と `<band>` のコードを Qwen-SVG のレポートどおりに音へ戻し（サイン窓の MDCT、係数は `10^(gain/20)·(q/9)²` 倍、1ホップずつ重ねて足す、ノットの間を補間した帯域ノイズ）、絵は SMIL の `<set>`・`<animate>`・`<animateTransform>` と CSS の `@keyframes`（タイミング関数、`steps()`、遅延、方向、fill モード）を当てて、任意の秒の状態で描きます。

```bash
docsvg media scene.svg --wav scene.wav --frames frames --at 1,3.5
```

```text
scene.svg: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them
scene.svg: caption 0.22-2.22 s: The lamp is lit.
scene.svg: caption 2.52-4.82 s: Ships can find the harbour now.
scene.svg: sound 5.00 s at 16000 Hz, 61 frame(s), 183 coefficient(s), 0 band(s); heard at 0.20-2.25 s
wrote scene.wav
drew 2 frame(s) in frames
```

- `--wav FILE` は音を 16 ビットモノラルの WAV に書き出すので、モデルが書いた音を人が聞けます。`--no-background` は帯域ノイズを省きます。レポートは乱数列を公開していないため、ノイズは帯域ごとの大きさは合っていますが、ファイル自身のデコーダーと同じサンプルにはなりません。
- `--frames DIR` に `--at 1,3.5` か `--every 0.5` を付けると PNG のコマを描きます（最大600枚）。`docsvg check --at 秒` は `--png` でその瞬間を1枚描きます。
- `caption-audio` は音を聞いて判定するようになりました。窓が書かれていないかどうかではなく、字幕の時間に -45 dBFS を超える音がデコード結果にないときに報告します。
- `--json` は、字幕、音が聞こえる区間、音声コードの問題、再生しなかったもの（`animateMotion`、`begin="click"`、疑似クラス付きの CSS セレクターなど）の注記を返します。

MCP では `play_media` が同じ一覧と、最大8つの秒のコマを画像で、`audio` を付ければ最大60秒の音を WAV で返します。`render_svg` は `at` を受け取ります。`docsvg prompt` は `<media>` の行に音が聞こえる区間を足します。モデル自身が秒・fps・サイズ・切り出しを選び、区間の音も聞くなら、`docsvg motion read` と `read_motion_video` ツールがエンコードなしの動画として答えます。[SVG のモーションを動画としてモデルに見せる](video-read.md)を見てください。

### check がファイルの中で調べるもの {#media-security}

モデルが書いた SVG は信頼できない入力です。スクリプト、イベントハンドラー、外部リンクに加えて、`docsvg check` は次のものを報告します。

- エンティティを宣言する DOCTYPE（`active-content`）と `<?xml-stylesheet?>` 命令
- スタイルシートや style 属性の、ほかのファイルへの `@import` と `url()`、`javascript:` や `expression()`
- `<foreignObject>`、`<iframe>`、`<object>`、`<embed>`、`href` を `javascript:` に変える `<animate>` や `<set>`、`xml:base`
- `<video>`、`<iframe>`、`<object>`、`<embed>`、HTML の `<audio src>` は `embedded-media`。SVG を HTML にインラインで表示したときだけ再生されます
- 中身が名乗る形式と違う、base64 やパーセントエンコードが壊れている、16 MiB を超える、幅か高さが 16,384 ピクセルを超える `data:` 画像（`embedded-image`）。SVG の data 画像は中身もあらためて調べます
- 要素が閉じる前に終わっているファイル（`malformed`）と、2回使われている id（`duplicate-id`）

`check --before` は、id のない部分の中の変更も、id を持ついちばん近い部分（なければ文書全体）の変更として数えます。名前のない子要素を変えて `--allow` をすり抜けることはできません。

## 確かめて直す: 比較・アウトライン・編集の範囲 {#feedback}

SVG 生成の研究では、同じ3つのことが繰り返し確かめられています。モデルは、自分の描いた絵を目標の絵と並べて見たとき、変える部品に名前を付けられるとき、頼まれていない部分がそのまま残るときに、よりうまくやります。docsvg は、どれも独自のモデルなしで行います。

### 絵と比べて採点する {#reference}

絵をなぞったり描き直したりした SVG は、元の絵と比べます。

```bash
docsvg check answer.svg --reference target.png --diff diff.png
```

```text
answer.svg: similarity to target.png: pixels 0.971, structure 0.956, edges 0.744 at 320 x 180; the SVG is about 527 tokens; differences in red in diff.png
```

- **pixels**: 1 から色の差の平均を引いた値です。目標が一色に近いと、空の絵でも高い点になるのであてになりません。その場合は docsvg が注意を付けます。
- **structure**: 8 × 8 ブロックごとの SSIM です。正確な色より、形やコントラストを見ます。
- **edges**: 輪郭がどれだけ合っているかです。塗りは見ません。部品の位置ずれは最初にここに出ます。
- **tokens**: SVG の大きさです。描画を使った学習では、必要以上に長いコードを減点します。同じように見てください。

`diff.png` は目標を薄くし、違うところを赤で示すので、モデルは違う部品だけを直せます。MCP では、`render_svg` に `reference` を渡すと、絵・差分・点数が返ります。描く・比べる・直すは、たいてい2回ほどで足ります。

### 部品の地図 {#outline}

`docsvg prompt FILE --mode outline` は、絵の代わりに、文字と、id を持つ要素すべてのアウトラインを送ります。アウトラインはファイルどおりに入れ子になり、各要素のページ上の箱が付きます。

```text
<outline>
rect#background [0, 0, 320, 180]
g#kite [135, 30, 185, 165] 2 shape(s)
  path#kite-sail [135, 30, 185, 100]
  path#kite-tail [156, 100, 169, 165]
g#captions [160, 170, 160, 170] 2 text(s)
</outline>
```

「`kite-tail` を左に10動かして」と言えば、1つの要素を名指しし、その場所も伝えられます。モデルには id で編集を頼み、必要な部品の SVG だけを送ってください。

### 編集を頼んだ範囲に収める {#edits}

```bash
docsvg check edited.svg --before original.svg --allow kite-sail
```

```text
edited.svg: unexpected-edit: kite-tail changed (stroke) but was not to be edited [kite-tail]
edited.svg: edits since original.svg: changed kite-sail (fill), kite-tail (stroke); 5 unchanged
```

要素は ID で対応させます。ID のないパスや字幕の `tspan` は、最も近い ID 付きの親要素の変更として検出します。子に ID があれば別々に判定します。この検査はソース比較です。ID 付き要素の外の変更は `(document)` として報告しますが、共有のスタイルや ID 付き要素の描画順などで見た目が変わることがあるため、他の箇所の見た目を守りたい場合は `--protect` も付けます（次の節）。SVG の構文が壊れている場合や ID が重複する場合、比較は未確認として報告し、変更なしとは判定しません。`--allow` がなければ、変更を一覧にするだけです。MCP では、`check_svg` が `before_svg` か `before_path` と、`allow` を受け取ります。

### 編集範囲の外の画素を確かめる {#protect}

```bash
docsvg check edited.svg --before original.svg --protect --approve 190,190,110,60
```

```text
edited.svg: protected-change: 128 of 255544 protected pixel(s) changed outside the approved regions, within 20,80,40,8
edited.svg: edits since original.svg: changed art (content), balloon (content); 0 unchanged
edited.svg: protected render check against original.svg: changed: 128 of 255544 protected pixel(s) changed within 20,80,40,8 (tolerance 0)
edited.svg: requested change: 140 of 6600 approved pixel(s) changed within 280,200,4,35
```

`--protect` は、2つのファイルを `--png` と同じ描画エンジンで、同じページの大きさと倍率で描き（スクリプトは実行せず、外部のものは読み込みません）、`--approve` の長方形の外で変わった画素を数えます。長方形は SVG の `viewBox` の単位で `x,y,幅,高さ` と書きます。`--mode outline` が示す箱と同じ単位です。`--approve` を繰り返せば複数の領域を指定でき、省けばページ全体を守ります。長方形に少しでもかかる画素は承認済みとみなすので、頼んだ変更の縁のアンチエイリアスは数えません。上の例では風船が長方形の中で 4 単位広がり、長方形の外で 8 × 8 の小物が動きました。128 画素、ページの 0.05 % 未満で、ページ全体の類似度では丸められて見えなくなる大きさです。

保たれたかどうかと、頼んだ変更は分けて報告します。守る画素のうちいくつが変わり、それがどの箱に収まるか（`damage`）、続いて承認した領域で変わった画素の数と場所です。領域の中で何も描かれなかった編集もこれで分かります。`--protect-tolerance N`（0〜255、既定は 0）は、画素の色や不透明度が N まで動いても変更と数えません。変わっていない画素は同じ描画エンジンで同じに描かれるので、既定は 0 です。共有のスタイル、継承される定義、重なった図形の描画順の変更は、上のソース比較では部品名が出ない（あるいは `(document)` だけの）場合でも、ここで見つかります。

この検査は静止した SVG が対象です。`width`、`height`、`viewBox`、`preserveAspectRatio` が違う場合、動きや音がある場合、スクリプトがある場合、描画エンジンが受け付けないファイル（外部参照、壊れたマークアップ）は `protection-unverified` で、合格にはしません。守る画素が変わった場合は `protected-change` です。どちらも終了コードは 1 です。JSON の `protected` には、`status`（`preserved`、`changed`、`unverified`）、`unverified`（理由）、`preservation` と `requested_change`（それぞれ `pixels`、`changed_pixels`、`damage`、`damage_pixels`）、`tolerance`、`approved`、`page`、画素での大きさが入ります。比較できなかったときは `preservation` がありません。MCP では、`check_svg` が `before_svg` か `before_path` と一緒に、`protect`、`approve`（`{x, y, width, height}` の一覧）、`protect_tolerance` を受け取ります。Rust では `document_svg::check::compare_protected` です。

## 機能の元になった研究 {#research}

| 研究 | 分かったこと | docsvg での使い方 |
|---|---|---|
| [Qwen-SVG](https://github.com/QwenLM/Qwen-SVG) 技術レポート (2026) | 絵・動き・文字・音を1つのコードの SVG にする。CodeAudio の形と、部品ごとの名前付きグループ | 役割ごとに数え、音声の形を確かめ、字幕を時刻つきで並べ、静止画を描く |
| [VGBench](https://arxiv.org/abs/2407.10972) (2024) | SVG は長いほどモデルの理解が落ち、高水準のテキストのほうが理解しやすい | `prompt` は文字を先に送り、SVG を短く保つ |
| [StarVector](https://arxiv.org/abs/2312.11556) (2023) | 画素の誤差はあてにならない。背景が無地なら空の SVG でも点が高い | `--reference` に構造と輪郭の点数を加え、一色の絵には注意を出す |
| [RLRF](https://arxiv.org/abs/2505.20793) (2025) | SVG を描画し、画素と輪郭の近さに報酬を与え、長いコードを減点すると、画像から SVG を作るモデルが良くなる | 同じ点数とトークン数を、学習済みモデルなしで出す |
| [SVGEditBench](https://arxiv.org/abs/2404.13710) (2024)、[UniSVG](https://arxiv.org/abs/2508.07766) (2025)、[OmniSVG](https://arxiv.org/abs/2504.06263) (2025) | SVG の答えを描画して比べて採点する（MSE、SSIM、学習済みの類似度）。小数や区切りを減らすとトークンが減る | `--reference`。`prompt` は小数1桁にする |
| [Chat2SVG](https://arxiv.org/abs/2411.16602) (2024) | 図形に id を付け、編集した id を申告させると、他の部分は保たれる。描いた絵を見せると、2回ほどで直る | `--before` と `--allow`、`--mode outline`、`reference` 付きの `render_svg` |
| [Keyframer](https://arxiv.org/abs/2402.06071) (2024) | モデルは名前付きのレイヤーに CSS キーフレームで動きを付ける。インラインの transform は先に外す必要があり、1要素ずつ頼むのがいちばんうまくいく | `animation-transform`、`animation-origin`、`animation-conflict` |
| [Vector Prism](https://arxiv.org/abs/2512.14336) (2025) | 動かす前に部品を意味でまとめると、動きにまとまりが出る | 部品に名前が付き、まとまっているかがアウトラインで分かる |

学習済みの指標（DINO、LPIPS、CLIP）には、docsvg が同梱しないモデルが要ります。ここでの点数は、モデルの要らないものです。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **モデルが書いた SVG は `<img>` を通してだけ表示する。** モデルが書くのは、自分で書いていない SVG です。[理由](web.md#safety)を見てください。

> [!WARNING]
> **使う前に回答を確認する。** [モデルが書いたものを確認する](#check)のとおり、`docsvg check` は壊れたマークアップ、はみ出したラベルや重なったラベル、ページ外の図形を見つけます。文字幅は推定なので、PNG も見てください。

> [!WARNING]
> **縮小しても ID は残す。** `bpmn-shape-Validate_Order` のような ID は、各要素が何かをモデルに伝えます。`--remove-metadata` は ID を残します。

> [!WARNING]
> **長い文書は収まらない。** まず `docsvg prompt --mode text --max-tokens N` で送り、SVG は必要なページだけに加えてください。

> [!WARNING]
> **トークン数は推定値。** `docsvg prompt` は文字数を 3 で割っています。実際のトークナイザーとは違うので、予算には余裕を持たせてください。

> [!WARNING]
> **SVG は画像の代わりにならない。** ページの見た目についての質問には PNG も送ってください（`docsvg check page.svg --png page.png` で描けます）。

> [!WARNING]
> **音を鳴らす SVG にはスクリプトが要ります。** 単独で開くかサンドボックス化したフレームで開き、インラインでは使いません。PNG・PDF・Office への変換は音も動きもありません。[コードとしてのメディア](#code-media)を参照してください。

> [!WARNING]
> **無地の絵では画素の点数があてになりません。** `structure` と `edges` も読み、`diff.png` を見てください。[絵と比べて採点する](#reference)を参照してください。

## 関連ページ {#related}

- [Markdown、スクリーンショット、SVG](llm-input.md): 同じスライドをモデルに 3 通りで渡した比較と、使い分け。
- [ダイアグラム](diagrams.md): few-shot の例の元になった BPMN、draw.io、Mermaid。
- [コマンドライン](cli.md#ai): `prompt`、`check`、`mcp`、そして SVG を整理し縮小するすべての方法。
- [変換結果を保存して参照する](library.md): エージェントのツールが使うライブラリ。
- [AI エージェント](https://ryusui-hiro.github.io/document-svg/ai.html): Claude Code と Codex のプラグインが従うルール。
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): 言語モデル向けの document-svg の要約。
