# few-shot のサンプル：決まった書式で業務フロー図を描かせる

[English](README.md)

SVG はテキストなので、`docsvg` で変換したページはそのままプロンプトに入れられます。
変換した図を2枚、手本として生成AIに見せると、同じページサイズ・図形・色・フォント・矢印で新しい図を描いてくれます。

| ファイル | 中身 |
|---|---|
| [`examples/order-fulfillment.svg`](examples/order-fulfillment.svg) | 手本1。[`../source/sample.bpmn`](../source/sample.bpmn) を `docsvg` で変換したもの |
| [`examples/invoice-approval.svg`](examples/invoice-approval.svg) | 手本2。[`source/invoice-approval.bpmn`](source/invoice-approval.bpmn) を `docsvg` で変換したもの |
| [`prompt.md`](prompt.md) | プロンプト全体。指示、ユーザーとアシスタントのやり取りとしての手本2つ、新しい依頼 |
| [`response/return-handling.svg`](response/return-handling.svg) | 新しい依頼に対してAIが書いた答え |

| 手本1 | 手本2 | AIの答え |
|---|---|---|
| <img src="examples/order-fulfillment.svg" alt="受注処理の図" width="260"> | <img src="examples/invoice-approval.svg" alt="請求書承認の図" width="260"> | <img src="response/return-handling.svg" alt="AIが描いた返品処理の図" width="260"> |

## 手本の作り方

`scripts/make_samples.py` が BPMN ファイルを `--no-metadata` で変換し、SVG を小さくしています。手本1枚あたり約 9 KB（約3,000トークン）です。

```bash
docsvg samples/source/sample.bpmn --output out --no-metadata
docsvg transform out/page-0001.svg --output examples/order-fulfillment.svg \
  --minify --precision 1 --remove-metadata
```

## 答えの出どころ

答えは Claude（モデル `claude-opus-5-5`）が Claude Code のセッションで `prompt.md` に答えて書いたものです。レイアウトは Claude が決め、2つの手本の要素の書き方をくり返す短い補助スクリプトでマークアップを書きました。ラベルに重なった矢印を1本だけ後から動かしています。BPMN ファイルから変換したものではありません。ハッシュとこの説明は [`../provenance.json`](../provenance.json) に記録しています。

AIが書いた SVG は、マークアップを読んでも分からない崩れ方をすることがあります。使う前に描画して確かめてください。サンプルのスクリプトもこの答えを同じ方法で確かめています。

```bash
docsvg reverse response/return-handling.svg --output check.png
```

自分の図で同じようなプロンプトを作る方法は、[AI向けガイド](https://ryusui-hiro.github.io/document-svg/ja/guide-ai.html#few-shot)にあります。
