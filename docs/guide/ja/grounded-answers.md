# 根拠つき回答の検証

`docsvg annotate verify-answer` は、文書について言語モデルが返した答えを、主張ごとにモデルを使わずに照合します（issue [#440](https://github.com/ryusui-hiro/document-svg/issues/440)）。モデルは答えを主張に分け、それぞれに文書内の位置（ページ、引用した文言、要素 id、矩形）を付けて返します。docsvg は手元の版でその位置をすべて引き、そこにない根拠を理由つきで落とします。

モデルが提案し、docsvg が確かめます。判定は文字列と数値の照合だけです。`supported` は「引用がその版の、その位置に実在し、主張の数値を含む」という意味で、主張が正しい、漏れがない、読み方が合っている、とは言いません。「文書に記載なし」は正しい答えとして扱い、失敗ではなく `abstained` と報告します。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- docsvg が読んだ形の文書：`docsvg manifest --output` が書いたフォルダー（マニフェストと要素インデックス。[アンカーと注釈](annotations.md)を参照）か、元のファイル。
- [`schemas/1.0/grounded-answer.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/1.0/grounded-answer.schema.json) の形の答え。Structured Outputs の strict モードには `grounded-answer.strict.schema.json` を使います（全フィールド必須、任意の値は `null`、セレクタの判別付きユニオンなし）。`docsvg annotate answer-schema [--strict | --report]` で表示できます。
- リポジトリの自作 fixture `tests/fixtures/grounding/`：架空の見積書と仕様書（2 版）、英語のデータシート、手で書いたフェイクの答え（正しい引用、書き換えた引用、存在しない引用、別ページ、旧版、曖昧、数値の書き換え、単位違い、引用なし、推論、計算）。モデルは使っていません。

## 答えを照合する {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 文書を一度インデックスする。答えは文書 id を名指しする
docsvg manifest estimate-v1.md --document-id fixture-estimate --output anchors/estimate

# 主張をすべて照合し、通った主張を残して根拠を描く
docsvg annotate verify-answer answer.json --manifest anchors/estimate/manifest.json \
  --kept kept.json --annotations evidence.json
docsvg annotate overlay evidence.json --manifest anchors/estimate/manifest.json \
  --page page-0001 --output evidence.svg --compose

# メモリ上でインデックスし、報告を JSON で出す
docsvg annotate verify-answer answer.json --input estimate-v1.md --json
```

### Rust

```rust
use document_svg::sdk::{self, grounding, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let answer: grounding::GroundedAnswer =
    serde_json::from_slice(&std::fs::read("answer.json")?)?;
let report = grounding::verify(&answer, &document.manifest, &document.indexes());
for claim in &report.claims {
    println!("{} {}", claim.id, claim.status.name());
}
let kept = grounding::kept_answer(&answer, &report);
```

### MCP

```json
{"name": "verify_answer",
 "arguments": {"answer_path": "answer.json", "input": "estimate-v1.md", "kept": true}}
```
<!-- /tabs -->

fixture の `tests/fixtures/grounding/answers/estimate-mixed.json` では主張ごとに 1 ブロックを出し、最後はこうなります。

```text
wrapped-line supported (1 of 1 citation(s) found)
  citations[0] on page-0001 (matched at level nfkc): "本見積の有\n効期限は発行日から３０日間です"
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote is not on page-0001 but on page-0002
number-changed number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0001: "1,200 円"
  number_mismatch at values[0]: 12000 is not in the cited text
unsupported: 9 of 26 claim(s) supported, 1 inferred only, 16 not; 19 of 30 citation(s) found on fixture-estimate (2 page(s), 2 index(es)), 11 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

終了コードは、すべての主張が supported か、引用が見つかった inferred か、答えが abstained のとき 0、それ以外や答えの形が壊れているとき 1、ファイルが読めないとき 2 です。

## 答えの形 {#answer}

| フィールド | 内容 |
| --- | --- |
| `document` | `documentId`（マニフェストのもの）と `revision`（モデルが読んだ版、マニフェストの `sourceSha256`） |
| `answerStatus` | `answered`、または主張なしの `not_in_document` |
| `claims[]` | `id`、`text`、`kind`、`citations`、`values`、`computation` |
| `kind` | `quoted`（引用が言っていること）、`computed`（引用した数値から式で計算した数。`computation` 必須）、`inferred`（モデル自身の結論） |
| `citations[]` | `pageId`（`page-0001`）か `page`（1 始まりの物理ページ番号）、そして `quote`（`exact`、`prefix`、`suffix`）、`elementIds`、`bbox`（ページのポイント）、SDK の `selectors` のどれか。`documentId` と `revision` の既定値は答えのもの |
| `values[]` | 主張が述べる数値と `unit` |
| `computation` | `formula`（入力名、数値、`+ - * /`、括弧）、`inputs`（名前、値、単位、引用）、`result`（値、単位、`decimals`） |

`page` は `docsvg prompt` と `read_pages` が付ける 1 始まりの物理ページ番号で、ページに印刷された番号ではありません。

## 何を確かめるか {#checks}

引用ごとに、この順で判定します。

| 状態 | いつ |
| --- | --- |
| `wrong_document` | 別の文書 id を名指している |
| `stale_revision` | 引用（または答え）の版が文書の `sourceSha256` と違う |
| `invalid` | ページがない、ページ id と番号が食い違う、探すものがない、引用が空 |
| `page_not_found` | 文書にそのページがない |
| `element_not_found` | 引用した要素がそのページにない |
| `quote_not_found` | 引用が文書のどのページにもない |
| `wrong_page` | 引用したページになく、別のページにある。`foundOn` が場所を示す。引用は移さない |
| `location_mismatch` | 引用はページにあるが、引用した要素、矩形、セレクタの中にない |
| `ambiguous` | 引用が複数回あり、prefix、suffix、要素、矩形で決まらない。`candidates` に候補を並べる |
| `found` | 引用どおりの場所に一度だけある |

次に主張ごとに判定します。すべての引用が見つかり、数値がその中にあれば `supported`。そうでなければ上の順で最初の問題、または `uncited`（引用のない quoted の主張や計算の入力）、`number_mismatch`（`values` や主張の本文の数値が引用にない）、`unit_mismatch`（数値はあるが単位が違う）、`computation_mismatch`（式が結果にならない）。`inferred` の主張はよくても `inferred_only` です。引用の一方が見つかり、もう一方が架空の主張は supported になりません。見つかった引用は `evidence` に残り、もう一方は `dropped` に入ります。

次の 3 つは、言葉はあっても今の数値ではない根拠で、それぞれ別の状態になります（[#503](https://github.com/ryusui-hiro/document-svg/issues/503)）。

- `struck_value`：数値が引用の中で取り消し線の付いた箇所にしかない。訂正版の資料が旧い金額を消すような場合です。要素の索引は取り消された文字を `struck` に記録します（[アンカーと注釈](annotations.md) を参照）。元の形式が文字に取り消し線を付けている場合（Word、PowerPoint、Excel、HTML、Markdown）は `line-through`、PDF のように別の細い線が文字の中ほどを横切る場合は `stroke` です。`stroke` は `docsvg prompt` と同じ規則（ベースラインから 0.1〜0.5 em 上、太さ 1/4 em 以下、端が文字から 1 em 以内）で判定するので、下線や表の罫線は取り消しになりません。`stroke` は描画からの推定です。旧い金額と新しい金額をまとめて引用しても、旧い金額は今の値になりません。
- `symbol_not_number`：引用した箇所が、表で数値の代わりに書く記号です。ダッシュ類（`-`、`―`、`ー`）、`X`・`×`、`*`、点や三点リーダー、`?`、`#`、`/`、または `n.a.`、`n/a`、`nd`、`nil`、`NaN`。秘匿の `X` は 0 ではありません。
- `blank_cell`：引用した要素や枠に文字がない（表の空欄など）。引用には `blank` が付きます。

記号の意味を決めるのは資料の凡例で、docsvg は推測しません。`--legend` で渡すと（JSON のオブジェクト、空欄はキー `""`）、理由に `meaning` として添えます。

```bash
echo '{"X": "秘匿", "-": "該当なし", "": "調査していない"}' > legend.json
docsvg annotate verify-answer answer.json --manifest anchors/stats/manifest.json --legend legend.json
```

Rust では `grounding::verify_with` に凡例入りの `VerifyOptions` を渡します。

## 引用の比べ方 {#normalization}

引用は 4 段階で探し、最初に見つかった段階を `matchLevel` として、文書の文言そのものを `documentText` として返します。答えの引用は書き換えません。

| 段階 | 規則 |
| --- | --- |
| `exact` | コードポイント単位で一致 |
| `whitespace` | CJK 文字（漢字、かな、CJK の句読点、全角形）に隣り合う空白は除く。日本語と中国語は空白なしで改行するため。それ以外の空白の連続（改行を含む）は空白 1 つ |
| `nfkc` | 不可視の書式文字（U+00AD、U+200B、U+200C、U+200D、U+2060、U+FEFF）を除き、Unicode NFKC にする。`４５` は `45`、`ﬁ` は `fi`、`℃` は `°C` |
| `hyphenation` | 行末で文字の後にあり、次の行が小文字で始まるハイフンは改行ごと除く。`speci-` / `fication` は `specification` |

どの段階でも、数値の途中で一致させません。`48,000 円` は `3,448,000 円` の中には見つかりません。大文字小文字、ほかのダッシュ、引用符、桁区切りは同一視しません。数値は `hyphenation` 段階の後で読みます（数字、任意の 3 桁区切りのカンマ、小数部）。`A-1`、`IP54`、`Q-2026-0042` のような識別子の中の数字は数値として扱いません。単位は数値の後（空白を挟んでよい）にあり、続けて英字が来ないとき（`kW` は `W` ではない）、または通貨記号として数値の前にあるときに、その数値の単位とみなします。

百分率に限り、数値内に空白がなく、カンマが一つでその後が1～2桁なら、小数として読みます。`0,25 %` はそのまま引用し、`value: 0.25`、`unit: "%"` を指定します。3桁区切りは従来どおりです（`1,250 %` は1250 %）。言語を判定する機能ではありません。別の値は別々のセルに入れるか、列挙のカンマの後に空白を入れてください。

PDF は文字間隔の調整のために一つの数値を分けて描くことがあり、索引では `2,`、`0`、`5` が改行で区切られた別々の要素になります。要素索引がそれらを一続きの文字列と示している場合（`continuesPreviousText`：同じ `TJ` 命令で、同じベースライン上に隙間なく描かれたもの）に限り、一つの数値として読みます。引用は索引のとおり（`2,\n0\n5\n \n%`）に書き、`value: 2.05` を指定します。一部の要素だけを引用しても、その部分だけの数値（`5 %`）の根拠にはなりません。引用、文字範囲、要素はそのまま保たれます。別の命令で描かれた文字、表の列、空白を挟んだ語はつなげません。PDF 以外の形式でもつなげません。

## モデルへの指示 {#prompting}

ページを id と位置つきのテキストで渡し、スキーマを指定し、「文書に記載なし」を許される答えにします。

```bash
docsvg prompt estimate-v1.md --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
次のページだけを根拠に答え、スキーマに合う JSON を返してください。
答えを主張に分け、各主張に、示されたとおりのページ番号を付け、ページの文言を
そのまま quote.exact に写してください。文言が表のセルにあるときは要素 id も付けます。
計算したときは kind を "computed" にして式と各入力の引用を付け、ページに直接
書かれていないことは "inferred" にします。ページに答えがなければ、answerStatus を
"not_in_document" にして主張を空にしてください。取り消し線の付いた数値（~~このように~~）は
答えに使わず、X・-・… のような記号や空欄は数値として読まないでください。
```

[AI プロンプト向けの SVG](ai.md) にもほかのツールと並べて同じ指示があります。

## 注意点 {#pitfalls}

> [!WARNING]
> `supported` は「正しい」ではありません。引用した文言がこの版の、その位置に実在し、主張の数値を含むというだけです。正しい文を引用しながら読み違えることはありえます。意味の正誤と、文書の外の事実は確かめません。

> [!WARNING]
> 版の食い違いは報告するだけで直しません。旧版で作った答えは、文言が残っていても `stale_revision` です。新しい版には新しい答えで照合するか、`revision` を省いて今の本文で引用を探してください。

> [!WARNING]
> PDF は 1 語を複数のテキスト要素に分けて描くことがあり、要素インデックスはその間に改行を入れます。`whitespace` 段階はこの改行を空白とみなすので、ページが `Val` と `ve` に分けて描いた所では `Valve` は見つかりません。インデックスの本文どおりに引用するか、要素 id を引用してください（[1語が複数の文字要素に分かれるとき](annotations.md#split-quote)を参照）。

> [!WARNING]
> 矩形は、文字サイズから推定したテキストの矩形と 2 ポイントの余裕で比べます。表のセルや行には要素 id を使い、矩形は同じ文言の繰り返しを見分けるときだけ使ってください。

> [!WARNING]
> 引用文のない citation の根拠は、指定した要素の文字だけです。隣り合っていない要素は別々のまとまりとして扱い、その間にある指定していない文字は根拠に含めません。ある要素の数値と別の要素の単位をつないで `12 mm` とはしません。値が入っている要素はすべて指定してください。

> [!WARNING]
> あるモデルが strict モードでこのスキーマを受け付けるか、実際の引用がどれだけ揺れるかは、ここでは確かめていません。モデルは動かしておらず、fixture は手で書いたフェイクです。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md)：照合が使うマニフェスト、要素 id、セレクタ、オーバーレイ。
- [AI プロンプト向けの SVG](ai.md)：`docsvg prompt`、`read_pages` と読み取り専用の `verify_answer` ツール。
- [ロボット作業カード](work-cards.md)：文書上で型付きの値と照合する根拠。
- [機能の一覧](capabilities.md)：各ランタイムの `grounded_answer` 操作。
