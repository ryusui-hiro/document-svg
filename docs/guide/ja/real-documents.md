# 実際の資料で試した結果

役所の説明資料、論文、業務フロー図、データ設計書、建物のモデルなど、公開されている 20 点を docsvg で変換し、使い方ごとに、できたことと、できなかったことをまとめます。

ほかのガイドの例は、このリポジトリのために作った資料です。このページで使うのは、別の目的で作られて公開されている資料です。ここに書いた数字と出力は、`main` からビルドした docsvg で実際に出たものです。

## 始める前に {#before}

- docsvg。[インストール](installation.md)を見てください。このページの結果には 2.3.0 より後の修正が要ります。
- 資料の一覧 [`examples/real-documents/corpus.json`](../../../examples/real-documents/corpus.json)。入手先の URL、SHA-256、ライセンスが書いてあります。資料そのものは、図に使った 2 点を除いて、リポジトリに入れていません。

## 使い方と結果の早見表 {#quick}

一覧の資料は、1 つのコマンドで手元に取れます。ハッシュが合わないファイルは捨てます。手元では `SHA256.形式` という名前になります。下のコマンドは、公開されているときの名前で書いています。

```bash
python3 scripts/fetch-scout-corpus.py examples/real-documents/corpus.json --cache real-docs
docsvg scout run examples/real-documents/corpus.json --cache real-docs --output record.json
```

| やりたいこと | 試した資料 | 結果 |
|---|---|---|
| [説明資料を Office なしで見る・配る](#slides) | デジタル庁の説明資料、PowerPoint 52 枚 | 52 枚すべて変換、警告 0 件 |
| [Word の報告書をブラウザで読む](#word) | 政府のデータモデルの報告書 2 点 | 2 点とも変換、中かっこの図形だけ省いたと警告 |
| [論文や資料を AI に読ませる](#ai) | 同じ説明資料と、ソフトウェア論文の PDF 2 本 | 52 枚で約 16,600 トークン、論文は 1 本 6,300〜7,000 |
| [AI の答えを原文と照らし合わせる](#verify) | 同じ説明資料と、わざと誤りを混ぜた答え | 5 つの主張のうち、誤りの 3 つをすべて指摘 |
| [業務の流れを関係者で確認する](#process) | BPMN の参照用ファイル 4 点 | 4 点とも変換、2 点は警告つき |
| [データ設計書を図にする](#models) | 政府のデータモデル、クラス図 4 点 | 4 点とも項目まで表示、警告 0 件 |
| [大きな Excel の一覧から必要なところを取り出す](#sheets) | 政府のコード一覧、印刷 184 ページ | 184 ページすべて変換、警告 0 件 |
| [建物や橋のモデルを CAD なしで見る](#models-3d) | 建物と橋の IFC | 形は分かるが、寸法と属性は出ない |
| [draw.io の図を公開する](#drawio) | データフロー図、ER 図、間取り図 | 2 点は警告 0 件、間取り図の家具は四角になる |

## 説明資料を Office なしで見る・配る {#slides}

**困りごと。** 役所や取引先の PowerPoint を、Office のない端末やブラウザで確かめたい。外部の変換サービスには出したくない。

```bash
docsvg 411_GIF説明資料.pptx --output out/slides
```

[政府相互運用性フレームワーク（GIF）](https://github.com/digital-go-jp/GIF)の説明資料（CC0）で試しました。図解、表、写真、SmartArt を使った 52 枚が、ページごとの SVG になります。文字は文字のまま残るので、ブラウザで検索できます。配るなら、[SVG のフォルダを HTML のギャラリーや PDF にまとめられます](cli.md#reverse)。

**できないこと。**

- 改行の位置は PowerPoint と同じになりません。文字の幅を見積もって折り返すので、長い段落では 1 行あたり数文字ずれます。
- アニメーションと動画は動きません。
- 資料が指定するフォント（この資料ではメイリオ）が見る人の端末になければ、別のフォントで表示されます。

## Word の報告書をブラウザで読む {#word}

**困りごと。** 仕様書や報告書が Word で届く。スマートフォンや Office のない端末で読む人にも、番号の付いた見出しと図表が崩れない形で見せたい。

```bash
docsvg 451-9_実装データモデル_見積（β版）.docx --output out/report
```

GIF の[全体概要](https://github.com/digital-go-jp/GIF)（430）と見積データモデル（451-9）の 2 点で試しました。章番号、見出しの網かけ、字下げ、①②③の箇条書き、目次、脚注、図、ページをまたぐ表が、ページごとの SVG になります。

**できないこと。**

- ページの切れ目は Word と同じになりません。LibreOffice では 16 ページと 15 ページ、docsvg では 15 ページと 13 ページでした。表の行が詰まって並ぶためです。「何ページの表」と指し示すときは、元の Word と番号を見比べてください。
- 文字のない図形は描きません。見積書の図では、脇の中かっこが抜け、警告が 1 件出ました。
- 文字は図を避けて回り込みません。

## 論文や資料を AI に読ませる {#ai}

**困りごと。** 資料をそのまま渡すとモデルが開けない。画像にすると、数字と見出しの組み合わせを読み違える。

```bash
docsvg prompt 411_GIF説明資料.pptx --mode text > slides.txt
docsvg prompt 10.21105.joss.05713.pdf --mode text > paper.txt
```

```text
(82.9, 196) 法人番号
(118.9, 218.7) 自由に利用可能(*) 。国税庁の法人番号公表サイト、gBizInfoで確認可能
(82.9, 242.8) 学校コード
```

これは説明資料の 36 枚目の一部です。行ごとに左上からの位置が付くので、字下げから見出しと説明の関係が分かります。論文でも、左の欄外にある投稿日や査読者名と本文が、`x` の値で分かれます。

| 資料 | 量 | 推定トークン数 |
|---|---|---|
| 説明資料（PowerPoint） | 52 枚 | 約 16,600 |
| 論文 [PyDGN](https://doi.org/10.21105/joss.05713)（PDF、CC BY 4.0） | 5 ページ | 約 7,000 |
| 論文 [10.21105/joss.06599](https://doi.org/10.21105/joss.06599)（PDF、CC BY 4.0） | 5 ページ | 約 6,300 |
| 報告書 430、451-9（Word） | 15 ページ、13 ページ | 約 6,300、約 7,100 |
| コード一覧（Excel） | 184 ページ | 約 128,000 |

コード一覧のように大きいファイルは、`--pages` で必要なページだけを渡すか、`--max-tokens` で止めてください。

**できないこと。** 写真や画面の画像に写っている文字は読みません。この説明資料にも、画像として貼られた表があります。

## AI の答えを原文と照らし合わせる {#verify}

**困りごと。** AI の答えにページ番号と引用が付いていても、本当にそこに書いてあるかは、人が開いて確かめるしかない。

```bash
docsvg annotate verify-answer answer.json --input 411_GIF説明資料.pptx
```

照合の働きを見るため、正しい主張 2 つと誤った主張 3 つを手で書きました。モデルの答えではありません。

```text
models supported (1 of 1 citation(s) found)
  citations[0] on page-0031 (matched at level whitespace): "コアデータモデルは、「連絡先」、「アクセシビリティ」、「子供預\nかり情報」の3つの追加データモデルが定義されています。"
where supported (1 of 1 citation(s) found)
  citations[0] on page-0036: "国税庁の法人番号公表サイト、gBizInfoで確認可能"
wrong-count number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0031: "3つの追加データモデルが定義されています"
  number_mismatch at values[0]: 4 is not in the cited text
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote was not found in the indexed text of page-0035 but matched on page-0036
made-up quote_not_found (0 of 1 citation(s) found)
  quote_not_found at citations[0]: "不動産IDは2025年度に義務化" was not found in the indexed text at any normalisation level
unsupported: 2 of 5 claim(s) supported, 0 inferred only, 3 not; 3 of 5 citation(s) found on gif-411 (52 page(s), 52 index(es)), 2 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

引用がスライドの中で 2 行に分かれていても見つけます。数の違い、ページの違い、原文にない引用は、それぞれ別の理由で落とします。答えの書き方は[根拠つき回答の検証](grounded-answers.md)にあります。

**できないこと。** 分かるのは、引用がそこにあり、数が合っていることだけです。引用の読み方が正しいか、大事なことが抜けていないかは判断しません。

## 業務の流れを関係者で確認する {#process}

**困りごと。** 業務フローをモデリングツールで描いても、確認する人はそのツールを持っていない。

```bash
docsvg C.1.0.bpmn --output out/process
```

![請求書を受け取ってから支払うまでの業務フロー。2 つの組織の間を、点線の矢印でメッセージが行き来する](https://ryusui-hiro.github.io/document-svg/assets/samples/real/invoice-receipt.svg)

*図：BPMN Model Interchange Working Group の参照用ファイル C.1.0（[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)）を docsvg で変換したもの。*

[参照用ファイル](https://github.com/bpmn-miwg/bpmn-miwg-test-suite)は、ツールどうしで図を受け渡せるかを確かめるために公開されています。組織の間のメッセージ、データ、注釈、期限などの記号まで、描いた人が置いた位置に出ます。

| ファイル | 結果 |
|---|---|
| A.4.1、C.1.0 | 警告 0 件 |
| B.2.0 | 図形のない要素が 3 つあり、省いたと警告 |
| C.7.0 | どの要素のものか分からない図形が 1 つあり、省いたと警告 |

**できないこと。** タスクの種類（人の作業、サービスなど）の記号と、繰り返しの印は描きません。位置の情報がない BPMN ファイルは変換できません。流れが正しいかどうかも調べません。

## データ設計書を図にする {#models}

**困りごと。** データモデルを Mermaid のテキストで管理しているが、項目を確かめたい業務側の人は、テキストのままでは読めない。

```bash
docsvg 451-9-1_見積データモデル_クラス図.mmd --output out/model
```

![見積情報のクラス図。見積情報に 17 項目が並び、役務、経費、諸費用の明細へ矢印が伸びる](https://ryusui-hiro.github.io/document-svg/assets/samples/real/estimate-model.svg)

*図：デジタル庁 GIF の見積データモデル（[CC0](https://creativecommons.org/publicdomain/zero/1.0/)）を docsvg で変換したもの。*

避難所、健康診断、調達、見積の 4 つのクラス図で試し、どれも項目、関係の名前、多重度まで警告なしで出ました。テキストを Git で管理し、[CI で SVG を作り直す](ci.md)と、設計書の図が古いまま残りません。

**できないこと。** 配置は docsvg が決めるので、Mermaid の公式ツールとは違う位置になります。項目の多いクラスを並べると、横に長い図になります。

## 大きな Excel の一覧から必要なところを取り出す {#sheets}

**困りごと。** 16 シートに分かれたコード表から、ある分類だけを確かめたい、あるいはモデルに渡したい。

```bash
docsvg 491-2_コード_コード一覧_20240814.xlsx --output out/codes
grep -l "<title>交通" out/codes/*.svg
docsvg prompt 491-2_コード_コード一覧_20240814.xlsx --mode text --pages 77-88
```

印刷すると 184 ページになる一覧を、印刷の設定どおりに分けて変換しました。各ページのタイトルは「交通 (1/12)」のようにシート名とその中のページなので、上の `grep` で必要なシートのページが分かります。

**できないこと。** 数式は計算し直しません。ファイルに保存されている値を表示します。並べ替えや絞り込みもできません。

## 建物や橋のモデルを CAD なしで見る {#models-3d}

**困りごと。** 届いた IFC ファイルが目当てのものか、専用ソフトを開かずに確かめたい。

```bash
docsvg Infra-Bridge.ifc --output out/bridge
```

[buildingSMART のサンプル](https://github.com/buildingSMART/Sample-Test-Files)（CC BY 4.0）の建物と橋で試しました。屋根や橋脚の形は分かります。

**できないこと。** 材質、属性、単位、通り芯は出ません。このことは、どちらのファイルでも警告に出ました。一方向から見た絵なので、測ったり、中を見たりはできません。離れた場所に方位記号がある建物のモデルでは、全体を収めるため、建物が小さく描かれました。

## draw.io の図を公開する {#drawio}

**困りごと。** 図は draw.io で描いているが、読む人には編集画面ではなく図だけを見せたい。

```bash
docsvg data-flow.drawio --output out/diagram
```

draw.io の[公開例](https://github.com/jgraph/drawio-diagrams)（Apache-2.0）3 点で試しました。データフロー図と ER 図は警告 0 件です。

**できないこと。** 間取り図では、家具が図形ライブラリの部品だったため四角で描かれ、警告が 17 種類出ました。壁、ドア、寸法は出ています。draw.io の図形ライブラリのファイルを `--stencils` で渡すと、その部品も描けます。

## 注意点 {#pitfalls}

> [!WARNING]
> **見本は 20 点です。** 同じ形式でも、ほかの資料で同じ結果になるとは限りません。自分の資料で試し、`conversion.json` の警告を見てください。

> [!WARNING]
> **警告 0 件は、元と同じ見た目という意味ではありません。** docsvg が省いたと分かっているものがない、という意味です。改行の位置やフォントの違いは警告に出ません。配る前に目で確かめてください。

> [!WARNING]
> **資料の著作権は、変換しても変わりません。** 公開されている資料でも、変換したページを配ってよいかは、元のライセンスで決まります。写真やイラストだけ条件が違うこともあります。

## 関連ページ {#related}

- [公開資料で変換の不具合を探す](scout.md): 自分で選んだ公開資料をまとめて試し、不具合を記録する。
- [PDF と Office 文書](office.md): 各フォーマットで何が描かれ、何が省かれるか。
- [ダイアグラム](diagrams.md): draw.io、BPMN、Mermaid などの図。
- [根拠つき回答の検証](grounded-answers.md): 答えの書き方と、判定の一覧。
- [変換レポートの読み方](reports.md): 警告の見方と、人が確認すべきページの選び方。
