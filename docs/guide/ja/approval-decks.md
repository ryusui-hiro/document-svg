# 稟議スライド

`docsvg compose deck` は、稟議のスライドをモデルには配置だけ書かせて作ります。モデルは各ページを [visual spec](compose.md) で書き、docsvg がそれを測って、直す点をページの絵といっしょに返し、全ページが通ったら編集できる PowerPoint 1 つ、PDF、ページごとの SVG と PNG を書きます（issue [#438](https://github.com/ryusui-hiro/document-svg/issues/438)）。

モデルは数字を打ちません。ページ上の金額・日付・件数はすべて `{{field}}` の差し込みで、[テンプレート](templates.md)と同じくデータから入ります。数字をそのまま書いた本文は戻されます。モデルが得意なこと（何をどこに置くか）はモデルに任せ、苦手なこと（数字、はみ出す文字、重なる箱）は docsvg が測ります。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- デッキファイル（`schemas/deck-1.0.schema.json`、`docsvg compose deck --schema` で出力）：ページの順番、データの項目、会社の見た目。
- データ：項目の値を並べた JSON オブジェクトか、1 行の CSV。
- モデルの答え。docsvg はモデルを呼びません。アプリがモデルを `SpecProvider` トレイトの後ろに置くか、自分でモデルを呼んで `--page` と `--check` で 1 つずつ確かめます。`--answers` は書き留めた答えを再生します。テストはこれで動きます。
- テーマが指定するフォントを、検査を動かすマシンに入れておくこと。日本語の本文には日本語フォントが要ります。ないと、どのフォントにもない文字としてすべて戻されます。
- リポジトリの架空の例 `tests/fixtures/deck/`：プレスラインの更新。3 つの案、費用の比較表、効果、承認事項があり、フェイクのモデルは 2 ページで最初の答えを間違えます。

## デッキを作る {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 全ページを検査に通してからデッキを書く
docsvg compose deck press-line-renewal.deck.json --data press-line-renewal.data.json \
  --answers press-line-renewal.answers.json --output out

# 自分でモデルを呼ぶアプリ向けに、1 ページずつ
docsvg compose deck deck.json --data data.json --page cost > request.json
docsvg compose deck deck.json --data data.json --page cost --check answer.json --png cost.png
```

### Rust

```rust
use document_svg::deck::{compose_deck_files, DeckOptions};
use document_svg::visual_spec::{ProviderRequest, SpecProvider};

struct MyModel;
impl SpecProvider for MyModel {
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String> {
        // request.context: ページ、キャンバス、テーマ、値つきの項目、規則、ひな形のページ
        // request.diagnostics: 直す点（hint つき）。request.rendered_png: 描いたページ
        call_your_model(request)
    }
}

let report = compose_deck_files("deck.json".as_ref(), "data.json".as_ref(),
                                &mut MyModel, "out".as_ref(), &DeckOptions::default())?;
assert!(report.complete);
```
<!-- /tabs -->

例では、ページごとに何回目で通ったか（案のページと費用のページは 2 回）、書いたファイル、PowerPoint で編集できるものが出ます。

```text
  page 2 options          passed after 2 attempt(s)
  page 3 cost             passed after 2 attempt(s)
  deck.pptx PPTX (15908 bytes, 5 page(s), vector)
  editable in PowerPoint: 63 text boxes, 39 shapes, 1 connectors, 0 tables (0 cells), 0 images
```

## デッキファイル {#deck}

```json
{
  "deck_version": "1.0",
  "id": "press-line-renewal",
  "title": "Press line renewal: request for approval",
  "locale": "en-US",
  "canvas": {"width": 960, "height": 540},
  "theme": {"preset": "light", "colors": {"primary": "#1f4e79", "accent": "#c55a11"}},
  "margin": 32,
  "fields": {
    "b_initial": {"type": "money", "currency": "JPY", "required": true},
    "decision_date": {"type": "date", "format": "MMMM D, YYYY", "required": true}
  },
  "pages": [
    {"id": "purpose", "kind": "purpose", "title": "Why we ask", "notes": "The presses are old and stop often."},
    {"id": "cost", "kind": "cost", "title": "Cost comparison", "examples": ["company/cost-slide.svg"]}
  ]
}
```

| キー | 中身 |
|---|---|
| `fields` | データの項目。[テンプレート](templates.md)と同じく `text`・`number`・`money`・`date`・`boolean` と、書き方（通貨、小数、接尾辞、日付の型、ロケール） |
| `pages` | 順番どおり。`kind` は `purpose`（目的）・`current_state`（現状）・`proposal`（提案）・`cost`（費用）・`effect`（効果）・`risk`（リスク）・`approval`（承認事項）。`title` は人が書きます。`notes` はモデルに渡す論点で、描かれません。`examples` はモデルに見せる見本のページ |
| `theme` | 会社の見た目を値だけで：名前つきの色、フォント、大きさ |
| `margin`・`align_tolerance` | 文字と絵のまわりの余白（既定 32）と、2 つの辺をそろえるべき近さ（既定 4。0 で検査しない） |
| `allow_literals` | 数字を含んでいてもそのまま書いてよい文字列。`ISO 9001` など |

`deck_id`・`deck_title`・`page_title`・`page`・`pages` はどのページにも出せる組み込みの項目です。種類ごとに短い説明とひな形のページ（タイトルの帯、本文、`{{page}} / {{pages}}` の入ったフッター）があり、モデルに渡されます。ひな形はどのキャンバスでも全検査を通ります。

`docsvg compose deck --extract-style slide.svg` は、docsvg で変換した会社のスライドが使う色とフォントを多い順に読み出し、テーマの候補を添えます。スライドそのものを外に出せないときは、この値だけを渡します。使う前に人が確かめてください。

## 数値はデータから {#numbers}

検査は、各要素の `text` と `alt`、ページの `meta` のタイトルと説明を、`{{...}}` と `allow_literals` を除いて見ます。数値の直書きとみなすのは次のものです。

- Unicode が数とする文字：半角・全角の数字、ローマ数字（Ⅲ）、丸数字（①）、分数、上付き文字、〇。数字の間の区切り（`1,980`、`3.5`、`2027-04-01`）、前の通貨記号、後ろのパーセント記号を含めます。
- 漢数字のすぐ後に量・期間・件数の単位が続くもの：円、年、か月、件、台、割、倍、パーセント記号（`一億二千万円`、`三年`）。

ふつうの語の中の漢数字（一部、統一、万一）は直書きではありません。見出しにも例外はありません。番号つきの見出しは `{{page}}` から番号を取り、数を名乗る必要がある見出しはその数をデータか `allow_literals` に入れます。直書きした値がある項目の値と同じなら、代わりに書く差し込みをヒントで示します（`{{b_initial}} (¥64,000,000)`）。

レポートには、各ページが出すすべての値、それを出す要素、出どころ（`data`・`default`・`built-in`）が並びます。`pages/NN-ID.model.json` には、モデルが書いたとおりのページが差し込みごと残ります。

## 検査して戻すもの {#checks}

| コード | 戻される場合 |
|---|---|
| `literal-number` | 本文が数値・日付・金額を直接書いている |
| `undefined-field`・`invalid-binding`・`missing-value` | 差し込みがどの項目も指していない、閉じていない、データに値のない項目を指している |
| `schema` と [compose のコード](compose.md#validate) | 答えが visual spec でない、ない id や絵を指している |
| `text-overflow`・`text-clipped` | 入っているフォントで描いた行が箱からはみ出す、切れる |
| `missing-glyph` | どのフォントにもない文字がある |
| `overlap` | 2 つの箱が一部だけ重なる。カードの上の文字のように一方がもう一方に収まるのはよい |
| `outside-margin` | 文字、絵、文字のある図形が縁から `margin` より近い、または何かがキャンバスの外に出る。文字のない帯や背景は縁まで届いてよい |
| `misaligned` | 2 つの辺（左と上。文字でない箱どうしは右と下も）が `align_tolerance` より近いのに等しくない |

重なりと辺は、描いたページを [ワークスペース](workspace.md) のクエリで測ります。重なりとそろいの指摘は一度に 12 件まで返し、残りは件数だけ返します。フォントが 1 つも入っていないときは、描いた文字を確かめられなかったことを `no-fonts` の警告で示し、レイアウトの見積もりで判断します。

## やり直しの流れ {#loop}

各ページは `visual_spec::generate` と同じやり直しの流れを、最大 `--max-attempts` 回（既定 3）通ります。依頼には次のものが入ります。

- `instruction`：ページの `notes` をそのまま。
- `context`：デッキ、ページ（種類、番号、タイトル、その種類で示すこと）、キャンバス、テーマ、余白と許容差、差し込みと描かれる値のついた全項目、検査の規則、ひな形のページ、ページの見本（見本の `.json` は正しい spec であること。`.svg` は文字列として渡し、256 KiB まで）。
- やり直しでは `previous_output`、`diagnostics`（それぞれ直し方の `hint` つき）、描けたときは描いたページの `rendered_png`。

`--page ID` は最初の依頼を出力します。`--check FILE` は答えを 1 つ確かめ、指摘と次の依頼を JSON で出力し、`--png` で絵を書き、戻されたときは終了コード 1 で終わります。

## ファイルとレポート {#report}

| ファイル | 中身 |
|---|---|
| `pages/NN-ID.svg`・`.png`・`.sidecar.json` | 通った各ページ。[compose](compose.md) が書くとおり |
| `pages/NN-ID.spec.json`・`.model.json` | 値を入れて描いた spec と、差し込みつきでモデルが書いた spec |
| `deck.pptx` | 全ページを、PowerPoint で編集できる図形・テキストボックス・グループ・コネクタ線に組み直したもの。`--pictures` なら各スライドを 1 枚の絵にします |
| `deck.pdf` | 全ページを 96 dpi の絵で |
| `deck.report.json` | すべての試行とその指摘、すべての値と出どころ、PPTX で編集できるもの（`editable`）と絵になったもの（`pictures`、スライドと理由つき）、`known_limits` |

デッキのファイルは全ページが通ったときだけ書きます。通ったページとレポートは必ず書きます。レポートのパスは相対で、時刻は入れないので、同じデッキ・データ・答えからはレポートも含めて同じファイルができます。`known_limits` には毎回、PowerPoint のコネクタが図形に貼り付かないこと、PDF が絵であること、テーマがスライドマスターではないこと、数値の検査が見つけないもの、検査はレイアウトを測るだけで中身の正しさは判断しないことを書きます。

## 完成したデッキを直す {#revise}

レビューのあとにデッキを作り直すと、だれも触れていないページまで変わります。`--revise` は、受け入れた指摘だけを完成したデッキに反映します。変わるのは指摘が名指しした要素だけで、ほかが変わっていないことも確かめます（Issue [#502](https://github.com/ryusui-hiro/document-svg/issues/502)）。

```bash
docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2
```

```json
{
  "revision_version": "1.0",
  "deck": "press-line-renewal",
  "requests": [
    {
      "id": "r-cost-note",
      "page": "cost",
      "elements": ["note"],
      "remark": "Say what the comparison means before the amounts.",
      "accepted_by": "Finance lead",
      "source": {"start_seconds": 61, "end_seconds": 68}
    }
  ]
}
```

| キー | 内容 |
|---|---|
| `page`、`elements` | ページの ID と、変えてよい要素の ID（`pages/NN-ID.model.json` にあるもの）。グループは中の要素すべてを指します。 |
| `remark` | 何を変えるか（文章） |
| `accepted_by` | 受け入れた人。名前のない依頼は断ります。名前が本物かどうかは確かめません。 |
| `allow_field_changes` | `true` にすると、今と違うデータ項目を文字に出せます。既定は `false` です。 |
| `source` | 任意。指摘の出どころ。モデルに渡し、記録にも写します。 |

スキーマは `docsvg compose deck --revision-schema` で出せます（`schemas/deck-revision-1.0.schema.json`）。モデルが返すのはページ全体ではなく、変更のリストです。

```json
{"changes": [{"op": "set_text", "id": "note", "text": "The lowest total wins. Over {{period}} that is {{recommended}}: {{b_total}}, against {{a_total}} and {{c_total}}."}]}
```

`op` は `set_text`、`set_style`、`set_placement` のどれかです。`--answers` には、このリストをページごとに、試行の順に入れます。自分でモデルを呼ぶアプリは、`--revise` と `--from` に `--page ID` を付けて依頼を出し、`--check FILE` で答えを 1 つずつ検査できます。

[ページの検査](#checks)はすべて行い、次の場合も差し戻します。

| コード | 差し戻す場合 |
|---|---|
| `outside-request` | そのページの依頼にない要素を変えた、または要素の追加・削除やテーマの変更をした |
| `changed-value` | 文字に出るデータ項目が変わる、または減る |
| `unanswered-request` | 依頼に対して何も変わっていない |
| `changed-other` | ほかの要素が動いた、または描き方が変わった（グリッドの隣など） |
| `covers-other` | 依頼にない要素の上に移した |
| `protected-change`、`protection-unverified` | 変えた要素の外で画素が変わった、または比べられなかった |

`--output` には、デッキの入っていないフォルダを指定します。前の版はそのまま残ります。出力はデッキの全ファイルと、変更記録です。

| ファイル | 内容 |
|---|---|
| `deck.revision.json` | 依頼ごとの、受け入れた人と変更前後の値。差し戻した答えとその理由。ページごとの前後の図の SHA-256 と画素の比較 |
| `deck.revision.md` | 同じ内容を人が読む形にしたもの |

依頼のないページは、前のファイルと 1 バイトも変わりません。最後まで通らないページがあれば記録に残し、デッキのファイルは書きません。

> [!NOTE]
> docsvg はモデルに頼む前に完成したデッキを描き直し、違うページがあれば `base-changed` で止まります。データ、デッキファイル、画像、docsvg の版のどれかが変わった場合です。先にデッキを作り直してください。

要素の追加や削除が要る指摘は扱いません。実際のモデルでは試していないので、モデルが指定した要素だけを変える割合はわかっていません。

### レビューの注釈から依頼を作る {#revise-annotations}

依頼は、デッキのファイルに付けた[注釈](annotations.md)から作れます。たとえば[会議の録画](meeting-remarks.md)から取り込んだ指摘のうち、[セッション](sessions.md)で人が承認したものです。

```bash
# Index the reviewed file, then turn what people accepted into requests
docsvg manifest out/deck.pptx --output anchors/v1
docsvg annotate revision-requests notes.json --manifest anchors/v1/manifest.json \
  --deck out --output requests.json

docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2

# Carry over the annotations that were not applied
docsvg manifest out-2/deck.pptx --output anchors/v2
docsvg annotate reanchor notes.json --from anchors/v1/manifest.json \
  --to anchors/v2/manifest.json --revised out-2 --output notes-v2.json
```

依頼になるのは、状態が `accepted` か `corrected` で、だれが決めたかとコメントがあり、場所がページの要素の上にある注釈です。docsvg が自分で受け入れることはありません。反映する前に `requests.json` を読んでください。`elements` を絞ったり、`allow_field_changes` を付けたりできます。依頼にならなかったものは理由とともに表示します。

| 理由 | 場合 |
|---|---|
| `not-decided`、`rejected` | まだだれも決めていない、または却下された |
| `no-name`、`no-remark` | 決めた人の名前がない、またはコメントがない |
| `not-found`、`no-element` | 場所がファイルに見つからない、または要素がない |
| `whole-page` | ページの全要素にかかっている。変える要素を自分で指定してください |

受け入れた注釈が依頼にならずに残ると、終了コードは 1 です。人の名前はモデルに渡す内容に入れません。`deck.pptx` では図形の名前で、`deck.pdf` と 1 ページの SVG・PNG では位置で要素を探します。対象は docsvg が書いたファイルそのものです。PowerPoint で保存し直すとハッシュが変わるため、断ります。

`--revised` を付けると、反映した注釈は新しい注釈ファイルに入りません。元の注釈ファイルと変更記録には残ります。ほかの注釈は、レビューの状態を保ったまま移ります。

改訂後のデッキの主張を出典の文書と照らすには、モデルに主張を[根拠付きの回答](grounded-answers.md)の形で出させ、次を実行します。

```bash
docsvg annotate verify-answer claims.json --manifest anchors/source/manifest.json
```

主張の一覧は docsvg では作りません。

## Structured Outputs と未確認の点 {#unverified}

visual spec のスキーマは `oneOf`、`if` つきの `allOf`、`propertyNames`、id をキーにした対応表（`placement`・`assets`・テーマの `colors`）、省略できるプロパティを使います。文書化されている Structured Outputs の strict のサブセットはどれも受け付けません。strict 用のスキーマにするには、対応表をすべて配列に、省略できるプロパティをすべて null を許す必須に変える必要があり、別の形式を並べて保つことになります。そこで docsvg は `strict` なしで spec を求め、自分で検証してやり直させます。スキーマからこれらの構造がなくなるとテストが失敗し、この判断を見直すきっかけになります。実際のモデルや API では次の点を確かめていません。

- API が非 strict でこのスキーマを受け付けるか、派生した strict のスキーマを受け付けるか。
- ページの PNG 1 枚が画像トークンをいくつ使うか、何枚渡すのがよいか。レポートは絵ごとのピクセル数とバイト数を残すので、試行ごとに API が返す使用量を記録して測ってください。
- 規則があってもモデルがどれくらい数字を書くか、1 ページに何回かかるか。
- 会社のスライドの代わりに取り出した色とフォントだけを渡して、見た目が十分近くなるか。

## 注意点 {#pitfalls}

> [!WARNING]
> 検査は測るだけで、判断はしません。通ったページでも、言っていることが違ったり、正しい数字が違う見出しの下にあったりします。提出の前にページとレポートの `values` を読んでください。

> [!WARNING]
> PowerPoint のコネクタはつなぐ図形に貼り付かず、ラベルは別のテキストボックスです。PowerPoint で箱を動かすと矢印が残ります。ページの spec を変えて作り直してください。

> [!WARNING]
> 文字はこのマシンのフォントで確かめます。デッキのフォントが入ったところで検査しないと、ここで通ったページが向こうではみ出すことがあります。

> [!WARNING]
> 言葉で書いた数（`twelve`、`十二`）は見つけません。依頼に規則を入れ、各ページの `model.json` を読んでください。

## 関連ページ {#related}

- [ビジュアル仕様から図を作る](compose.md)：各ページの spec と、形式ごとに残るもの。
- [データから制作物を作るテンプレート](templates.md)：項目、型つきの値、差し込み。
- [推論のための視覚ワークスペース](workspace.md)：重なりとそろいの検査に使う幾何のクエリ。
- [AI プロンプト向けの SVG](ai.md)：few-shot の見本と、モデルが書いたものの検査。
- [OpenAI Responses API から docsvg のツールを使う](responses-api.md)：API を呼ぶアプリから docsvg のツールを動かす。
