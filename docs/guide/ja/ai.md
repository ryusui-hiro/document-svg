# AI プロンプト向けの SVG

docsvg はファイルのページを、言語モデルがテキストとして読んで真似できる SVG に変えます。

SVG はテキストです。言語モデルは SVG を読み、引用し、比較し、書けます。そのため docsvg は、人が使うファイル（スライド、スプレッドシート、CAD 図面、図、スキャン画像）と、それらを開けないモデルとの橋渡しになります。ファイルを変換すれば、そのページはモデルが理解できるテキストになります。各図形の位置、色、書かれている文字も含まれます。

このガイドでは 3 つの使い方を紹介します。モデルに文書を読ませる使い方、変換した SVG を **few-shot の例** として使い、モデルに自分たちのスタイルで新しい図を描かせる使い方、モデルが書いたものを確認する使い方です。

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

## SVG がプロンプトに向いている理由 {#why}

- **テキストとレイアウトが一緒に入っている。** ラベルはテキスト（`<text>`）のまま残り、すべての図形に座標があります。モデルは SVG だけを見て「*Validate order* の次はどのボックスか」に答えられます。
- **多くの種類の元ファイルが 1 つのフォーマットになる。** PowerPoint のスライド、draw.io の図、BPMN のプロセス、DXF の間取り図が、どれも同じ種類の SVG になります。そのため 1 つのプロンプトの書き方ですべてに対応できます。
- **モデルが真似できるスタイル。** 色、線の太さ、フォント、角の丸み、矢印の形が属性として書き出されています。2〜3 個の例を見せれば、モデルはそれを正確に再現できます。図の画像では、ここまで正確には伝わりません。
- **出力を確認できる。** モデルが返すものも SVG なので、docsvg で解析し、PNG に描画し、PowerPoint や draw.io のファイルにまとめられます。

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

## モデルが書いたものを確認する {#check}

```bash
docsvg transform answer.svg --output checked.svg          # fails if it is not well-formed SVG
docsvg reverse answer.svg --output answer.png              # look at it
docsvg reverse answer.svg --output answer.pptx             # hand it to people who use PowerPoint
docsvg reverse answer.svg --output answer.drawio           # keep editing it in draw.io
```

モデルが書いた SVG を人に見せるときは、自分で書いていないほかの SVG と同じく、必ず `<img>` を通してください（[理由](web.md#safety)）。

## モデルに文書を読ませる {#read}

スライド、スプレッドシート、図面について質問するには、ファイルを変換してページをプロンプトに含めます。

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
prompt = "Here are the slides of our Q3 review as SVG, one per page.\n\n" + "\n\n".join(
    f"<page number=\"{i}\">\n{svg}\n</page>" for i, svg in enumerate(pages, start=1)
)
prompt += "\n\nWhich slide shows the revenue by region, and which region grew most?"
```

長い文書では、必要なページだけ、またはテキストだけを送ってください。Rust の `convert_bytes` は、各ページのテキスト片を位置とあわせて渡します。

## アシスタントに docsvg を実行させる {#assistants}

Claude Code と Codex のプラグインを入れると、アシスタントが自分で `docsvg` を実行し、`conversion.json` を読み、何が近似されたかを伝えるようになります。[インストール](installation.md#assistants)のとおりにインストールしてください。プラグインが従うルールは [AI エージェント](https://ryusui-hiro.github.io/document-svg/ai.html)のページにあります。言語モデル向けの要約は [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt) にあります。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **モデルが書いた SVG は `<img>` を通してだけ表示する。** モデルが書くのは、自分で書いていない SVG です。[理由](web.md#safety)を見てください。

> [!WARNING]
> **使う前に回答を確認する。** [モデルが書いたものを確認する](#check)のとおり、整形式でない SVG には `docsvg transform` が失敗します。

> [!WARNING]
> **縮小しても ID は残す。** `bpmn-shape-Validate_Order` のような ID は、各要素が何かをモデルに伝えます。`--remove-metadata` は ID を残します。

> [!WARNING]
> **長い文書は収まらない。** 長い文書のすべてのページを送るのではなく、必要なページだけ、またはテキストだけを送ってください。

## 関連ページ {#related}

- [ダイアグラム](diagrams.md): few-shot の例の元になった BPMN、draw.io、Mermaid。
- [コマンドライン](cli.md#transform): SVG を整理し、縮小するすべての方法。
- [AI エージェント](https://ryusui-hiro.github.io/document-svg/ai.html): Claude Code と Codex のプラグインが従うルール。
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): 言語モデル向けの document-svg の要約。
