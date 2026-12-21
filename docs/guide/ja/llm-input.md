# Markdown、スクリーンショット、SVG：LLM に文書を渡す方法

スライドや表計算、図を言語モデルに渡すよくある 3 つの方法を、同じファイルで試し、それぞれが何を残し、どれだけかかり、いつ使うべきかを比べます。

モデルは `.pptx`、`.xlsx`、`.drawio`、`.dxf` のファイルを開けません。先に何かがテキストか画像にする必要があり、その段階で何が残るかで、モデルが答えられることが決まります。多くの場合、問題は「モデルが読めるか」ではなく「正しい数字を正しい見出しと組み合わせられるか」です。

## 始める前に {#before}

- docsvg をインストールしておきます。[インストール](installation.md)を見てください。
- `samples/source/` のサンプルを使うため、リポジトリのチェックアウト。
- Markdown の列を再現するには [MarkItDown](https://github.com/microsoft/markitdown)。下の出力は MarkItDown 0.1.10 と、`main` からビルドした docsvg 2.3.0 のものです。

## 1 枚のスライドで試す {#quick}

サンプルのスライド 2 には、4 つの数値、四半期売上の棒グラフ、3 つの要点があります。

![サンプルのスライド 2：4 つの数値、Q3 FY25 から Q3 FY26 までの売上の棒グラフ、3 つの要点](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

同じスライドを 3 通りで取り出します。

```bash
markitdown samples/source/sample.pptx                                   # Markdown
docsvg prompt samples/source/sample.pptx --mode text --pages 2          # 位置つきのテキスト
docsvg prompt samples/source/sample.pptx --mode both --pages 2          # テキストと、ページの SVG
```

Markdown への書き出しは文字をすべて残しますが、棒の値と四半期の名前は別々のリストになり、しかも並びが逆です。

```text
Quarterly revenue, $M

Key takeaways
48.2
Enterprise renewals drove 64% of new ARR; net revenue retention reached 118%.
Gross margin rose 2.1 pts after moving batch jobs to reserved compute.
Q4 focus: close the EMEA pipeline gap and launch Forecast Studio.
43.0
41.8

39.1
36.4

Q3 FY25
Q4 FY25
Q1 FY26
Q2 FY26
Q3 FY26
```

上から順に組み合わせたモデルは、Q3 FY25 を 4,820 万ドルと答えます。正しくは 3,640 万ドルです。`docsvg prompt` では各行の先頭に、ページ上の位置（左上からのポイント単位の `(x, y)`）が付くので、見出しの真上にある値はほぼ同じ `x` になります。

```text
(316.6, 228.3) 48.2
(252.6, 240.8) 43.0
(188.6, 243.7) 41.8
(124.6, 250.2) 39.1
(60.6, 256.6) 36.4
…
(53.9, 365) Q3 FY25
(117.9, 365) Q4 FY25
(181.9, 365) Q1 FY26
(245.9, 365) Q2 FY26
(309.9, 365) Q3 FY26
```

要点の文も位置を保ちます。グラフの右の `x = 432` から始まるので、グラフの値に混ざりません。

取り消し線の付いた文字は、Markdown と同じ `~~` で囲んで渡します。取り消された金額を今の値と取り違えないためです：`(160, 92) ~~1,200,000~~` の隣に `(220, 92) 1,350,000`。Word・PowerPoint・Excel は取り消し線の範囲を文書自体が持っています。HTML（`<del>`・`<s>`・`<strike>`・`text-decoration: line-through`）と Markdown（`~~…~~`）も、表のセルも含めて（コードは除く）同じく印が付き、絵にも線を引きます。PDF では取り消し線が文字とは別の線なので、ベースラインから 0.1〜0.5 em 上を細い横線（線、または細く塗った帯）が横切り、その線の端が文字から 1 em 以内にあるときに取り消し線とみなします。下線や表の罫線は対象になりません。

## それぞれが残すもの {#compare}

| | Markdown への書き出し | スクリーンショット（PNG） | docsvg `--mode text` | docsvg `--mode both` |
|---|---|---|---|---|
| 正確な文字 | 残る | 画素から読み取る | 残る | 残る |
| それぞれがどこにあるか | 残らない | 見えるが数値ではない | 行ごとに `(x, y)` | 残る。図形もすべて |
| グラフの値と見出しの対応 | 当てにならない | モデルが正しく読めれば | 位置で分かる | 位置と図形で分かる |
| 色、図形、線 | 残らない | 残る | 残らない | SVG で残る |
| `71.4%` と表示されたセル | `0.714004`（保存されている値） | `71.4%` | `71.4%` | `71.4%` |
| スライド 2 の推定トークン数 | 約 200 | 1440 × 810 の画像で約 1,550 | 約 360 | 約 2,400 |
| モデルも GPU もなしで動く | 動く | 描画する道具が要る | 動く | 動く |

Markdown と docsvg のトークン数は、`docsvg prompt` と同じく文字数を 3 で割った推定です。画像の数字は、Claude の「幅 × 高さ ÷ 750」の目安で計算しました（[Vision](https://platform.claude.com/docs/en/build-with-claude/vision)）。ほかのモデルでは数え方が違います。

## サンプルで測った数字 {#measured}

各サンプルの全ページを、同じ方法で見積もりました。

| サンプル | Markdown への書き出し | docsvg `--mode text` | docsvg `--mode svg` |
|---|---|---|---|
| 表のある PDF、2 ページ | 約 180 | 約 260 | 約 3,000 |
| PowerPoint、2 スライド | 約 270 | 約 470 | 約 2,600 |
| 書式つきの Word、2 ページ | 約 1,200 | 約 1,700 | 約 23,500 |
| Excel ブック、5 シート | 約 4,700 | 約 9,100 | 約 159,000 |
| draw.io、3 ページ | 約 1,900（ファイルの XML そのまま） | 約 360 | 約 2,500 |

目立つのは 2 点です。

- **位置つきのテキストは、Markdown と同じくらいから 2 倍まで。** 増える分は座標です。表計算はセルごとに位置を持つので一番かさみます。必要なシートだけを `--pages` で送ってください。
- **SVG は高くつきます。** 図が大事なページだけに、`--mode both --pages 7` のように付けます。

知らない形式に出会った Markdown 変換ツールは、ファイルをそのままテキストとして渡します。draw.io の図なら中身の XML で、docsvg のテキストの 5 倍のトークンを使っても、矢印がどの箱を指しているかは分かりません。DXF 図面は生のグループコードのまま届きます。

## どれを使うか {#choose}

| 手元にあるもの | 使うもの |
|---|---|
| 長い報告書、契約書、記事を、検索（RAG）のために分割したい | そのために作られた Markdown 変換ツール。MarkItDown、[Docling](https://github.com/docling-project/docling)、[Marker](https://github.com/datalab-to/marker) など |
| 文字の層がないスキャン | OCR の道具か、画像を読めるモデル。docsvg はスキャンを描きますが、文字は読みません |
| スライド、ダッシュボード、表計算、帳票など、隣にあるものとの関係で数字の意味が決まるもの | `docsvg prompt --mode text` |
| 形が大事なグラフ、間取り図、図 | そのページだけ `docsvg prompt --mode both`。色が大事なら PNG も |
| 答えの出どころを示してほしい質問 | `--mode outline` と[根拠つき回答の検証](grounded-answers.md)。主張ごとにページを示させ、確かめます |
| 人のためにスライドや図を描かせたい | SVG の例を渡して SVG で受け取り、[`docsvg check`](ai.md#check) と `docsvg reverse --editable` で PowerPoint か draw.io にする |

組み合わせても使えます。よくあるのは、全ページをテキストで送り、質問に関係する 2 ページだけ SVG を添え、人が見る 1 ページを PNG にしておく形です。

## エージェントに選ばせる {#agents}

MCP サーバーを渡せば、Claude Code、Codex、GitHub Copilot などのエージェントが、モードとページを自分で選び、トークンの上限で止めます。

```bash
claude mcp add docsvg -- docsvg mcp
```

`read_pages` ツールは `docsvg prompt` と同じテキストを返します。`convert_document` は SVG のページを書き出し、`render_svg` はエージェントが目で見たいときに 1 ページを PNG に描きます。サーバーは、起動時に指定したフォルダの中しか読み書きしません。OpenAI Responses API のアプリも同じツールを使えます。[Responses API のガイド](responses-api.md)を見てください。

## 注意点 {#pitfalls}

> [!WARNING]
> ここでのトークン数は推定です。テキストは文字数 ÷ 3、Claude の画像は幅 × 高さ ÷ 750 で計算しています。お使いのモデルのトークナイザーでは別の数字になり、画像の数え方は提供元ごとに違います。費用で選ぶ前に、自分のファイルで比べてください。

> [!WARNING]
> 位置が示すのは、文字が描かれている場所で、意味ではありません。`x` が同じ 2 つの数字はたいてい同じ列ですが、モデルが組み合わせを間違えることはあります。使った行を引用させ、大事なときは[根拠つき回答の検証](grounded-answers.md)で確かめてください。

> [!WARNING]
> 画像の中の文字は読みません。スキャンした PDF やホワイトボードの写真は、画像だけでテキスト行のないページになり、`docsvg prompt` にはモデルが引用できるものがありません。

> [!WARNING]
> 変換に警告があると、`docsvg prompt` はそれを最初に `<warnings>` タグで出します。プロンプトから消さないでください。図形を仮の四角で描いたなど、どこが近似なのかをモデルに伝えるものです。

## 関連ページ {#related}

- [AI プロンプト向けの SVG](ai.md): トークンの上限、few-shot の例、モデルが書いたものの点検。
- [根拠つき回答の検証](grounded-answers.md): ページと引用を示した主張を、モデルなしで確かめる。
- [稟議スライド](approval-decks.md): モデルはスライドのレイアウトだけを決め、数字はすべてデータから入る。
- [OpenAI Responses API から docsvg のツールを使う](responses-api.md): OpenAI のアプリから同じツールを使う。
- [コマンドライン](cli.md#ai): `docsvg prompt` のすべてのオプション。
