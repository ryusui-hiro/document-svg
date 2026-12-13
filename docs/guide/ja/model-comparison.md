# モデル間の注釈の突き合わせ

`docsvg annotate compare` は、同じ文書について複数のモデル（または人）が付けた注釈や回答を同じ位置でそろえ、食い違ったところだけを人に見せます（issue [#441](https://github.com/ryusui-hiro/document-svg/issues/441)）。2 つ以上の注釈サイドカーか根拠つき回答を渡すと、手元の版でそれぞれを解決し、位置で対応を取り、位置ごとに `agree`・`disagree`・`only_in` に分けます。解決できなかったものと別の版で作られたものは分けて示します。

何も代わりに決めません。多数決はしません。2 つのモデルが `error`、1 つが `ok` と言っていれば、それは食い違いであって `error` の採用ではありません。`agree` は「入力どうしが同じ位置で同じことを言っている」という意味で、正しいとは言いません。レビュー待ちに入るのは `disagree` と `only_in` だけで、未決定の提案として入り、判断は[セッション](sessions.md)の人に残ります。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- docsvg が読んだ形の文書：`docsvg manifest --output` が書いたフォルダーか、元のファイル（[アンカーと注釈](annotations.md)を参照）。
- その文書についての入力 2 つ以上：`origin` に provider・model・run を記した注釈サイドカー（`schemas/1.0/annotation.schema.json`）か、根拠つき回答（[根拠つき回答の検証](grounded-answers.md)を参照）。どう作ったかは問いません。docsvg はモデルを呼びません。
- リポジトリの手書き fixture `tests/fixtures/annotation-compare/`：`tests/fixtures/grounding/` の架空の見積書に 3 つのフェイクのモデルが付けたサイドカー、その第 2 版で作ったサイドカー 1 つ、フェイクの根拠つき回答 2 つ。

## 2 つのモデルを突き合わせる {#quick}

<!-- tabs -->
### コマンドライン

```bash
docsvg annotate compare model-a.json model-b.json --input estimate-v1.md

# レポート、レビュー待ち、ページごとの色分けオーバーレイを書く
docsvg annotate compare model-a.json model-b.json model-c.json \
  --manifest anchors/estimate/manifest.json \
  --report comparison.json --review review.json --overlay compare-overlay

# 食い違いをセッションのレビュー待ちに入れ、人が決める
docsvg session open --manifest anchors/estimate/manifest.json \
  --session-id s-1 --level review --output s-1.json
docsvg annotate compare model-a.json model-b.json \
  --manifest anchors/estimate/manifest.json --session s-1.json --commands queue.json
docsvg session replay s-1.json queue.json \
  --manifest anchors/estimate/manifest.json --output s-1.json
```

### Rust

```rust
use document_svg::sdk::{self, compare, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let inputs = ["model-a.json", "model-b.json"].map(|name| compare::CompareInput {
    name: name.into(),
    value: serde_json::from_slice(&std::fs::read(name).unwrap()).unwrap(),
});
let report = compare::compare(&inputs, &document.manifest, &document.indexes(),
                              &compare::CompareOptions::default())
    .map_err(anyhow::Error::msg)?;
for finding in &report.disagree {
    println!("{} on {}: {} items", finding.id, finding.page_id, finding.items.len());
}
let queue = compare::review_set(&report); // 未決定の提案
```

### MCP

```json
{"name": "compare_annotations",
 "arguments": {"sidecar_paths": ["model-a.json", "model-b.json"],
               "input": "estimate-v1.md", "review": true, "page": "page-0001"}}
```
<!-- /tabs -->

fixture の `model-a.json` と `model-b.json` では次のように出力します。

```text
input 1: model-a.json (fixture/fake-model-a/run-a)
input 2: model-b.json (fixture/fake-model-b/run-b)
disagree cmp-f00b9bdc7601220f on page-0001 (mismatch)
  input 1 commissioning [fake-model-a]: {"label":"ok","value":null}
  input 2 b3 [fake-model-b]: {"label":"error","value":null}
only_in cmp-10969b38c38be55f on page-0001, nothing from input 2
  input 1 delivery [fake-model-a]: {"label":"ok","value":null} at "受注後４５日以内"
...
agree cmp-2ac7f0c9c1936083 on page-0001 (normalized)
  input 1 unit-price [fake-model-a]: {"label":"price","value":"1,200"} at "1,200 円"
  input 2 b1 [fake-model-b]: {"label":"Price","value":1200} at "1,200 円"
unresolved: input 1 lump-sum (ambiguous): "1 式" occurs 2 times on page-0001; add a prefix or suffix
unresolved: input 2 b6 (orphaned): "有効期限は発行日から６０日間" is not in the text of page-0001
set apart: input 1 old-revision: made on revision 29eac787… of the source, not b952dadf…; carry it over with docsvg annotate reanchor (reanchor_annotations) and compare again
2 agree, 1 disagree, 4 only in some inputs, 2 unresolved, 1 set apart; 2 of 2 input(s) compared on fixture-estimate; 6 item(s) for review.
```

終了コードは、すべて一致したとき 0、人が見るものが残ったとき（食い違い、片方だけの指摘、解決できない注釈、分けたもの）やファイルを読めなかったとき 1 です。読めなかった場合はエラーが理由を示します。

## 位置の対応の取り方 {#matching}

注釈はすべて注釈のリゾルバで解決するので、同じセルを指す引用・要素 id・矩形が出会えます。同じページの、入力の違う 2 つの項目は、次の順で同じ位置とみなします。

| 方法 | 条件 |
| --- | --- |
| `text` | 両方にテキスト範囲があり（引用、テキスト位置、テキスト要素）、範囲が `--text-overlap` 以上重なる（共有文字数 ÷ どちらかに含まれる文字数、既定 0.5）。両方にテキストがあるときはこれだけで決めます。同じ段落の別の語句は、同じ要素ではなく別の位置です |
| `element` | それ以外で、同じ要素の集合を指す（要素 id、またはちょうどその要素を囲む矩形） |
| `region` | それ以外で、矩形が `--iou` 以上重なる（共通部分 ÷ 和、既定 0.5） |

1 つの指摘には入力ごとに最大 1 項目しか入らず、どの 2 項目も対応しています。隣どうしの連鎖で、重ならない 2 か所がつながることはありません。既定値は fixture から決めました。fixture では、2 つのモデルが同じ位置を指したときの重なりは 0.56〜1、別の位置どうしは 0 です。レイアウトの詰まり方が違う文書では別の値が要ることがあります。レポートの `pairs` に、対応した組ごとの方法と重なりが入ります。

## 言っていることの比べ方 {#statements}

項目が言っていることは `label` と `value` です。どちらもないときは `comment` です。`kind` は比べません。根拠つき回答の主張は `values`（単位つきの数値）、なければ主張の文で比べます。照合の状態は含めません。

| `statement` | 条件 |
| --- | --- |
| `exact` | JSON が同じ |
| `normalized` | Unicode NFKC、[根拠つき回答](grounded-answers.md#normalization)の空白の規則、小文字化、末尾の句読点の除去のあとで同じ。`,` と `_` を除くと数値になる文字列はその数値（`"1,200"` は `1200`） |
| `mismatch` | それ以外 |

そのうえで指摘を分けます。

| グループ | 条件 |
| --- | --- |
| `agree` | 比べた入力すべてに項目があり、`exact` か `normalized` |
| `disagree` | 2 項目以上あり、`mismatch` |
| `only_in` | 比べた入力の一部に何もない（`missing` に列挙） |

`orphaned`・`ambiguous`・`invalid`・`unsupported` に解決された注釈と、照合に通らなかった主張は、理由つきで `unresolved` に入ります。別の文書、別の版（`sourceSha256`）、別のレンディションで作られた入力全体や個々の注釈は、理由つきで `setApart` に入ります。先に `docsvg annotate reanchor` で移してください。JSON が同じ入力の 2 つめは `duplicate` として分けます。

## レポートとレビュー待ち {#report}

レポート（`schemas/1.0/annotation-comparison.schema.json`）は入力を JSON の SHA-256 の順に番号付けして並べるので、渡す順番を変えても 1 バイトも変わりません。どの項目も入力の `origin`（provider・model・run id）、セレクタと本文、矩形、要素、テキスト範囲、その位置の文書自身の文字列を保ちます。指摘の id は `cmp-` とページ・項目の入力・注釈 id から作る 16 桁の 16 進数です。時計は読みません。

`--review`（MCP では `review`、Rust では `review_set`）は、レビュー待ちを注釈サイドカーとして書きます。`disagree` と `only_in` の項目ごとに未決定（`needs_review`）の提案 1 つで、origin を保ち、食い違いでは `conflictsWith` で相手側を示します。`--session` と `--commands`（MCP では `session`、Rust では `review_commands`）は、セッションの現在の版と表示に対する `propose` コマンドを書きます。`docsvg session replay` で適用し、人がセッションで承認か却下をします。提案は人が作ったものや決めたものを上書きしないので、突き合わせて入れ直しても決定は残ります。`--overlay DIR` は指摘のあるページごとに、`agree` を緑、`disagree` を赤、`only_in` を暗い黄色で描きます。どれも未決定なので破線です。

## 注意点 {#pitfalls}

> [!WARNING]
> `agree` は「正しい」ではありません。2 つのモデルが同じ誤読で一致することもあります。自信のある誤答が見つかるのは、別のモデルが同じ位置を見て違うことを言ったときだけです。

> [!WARNING]
> 言っていることは文字列と数値で比べます。表記の違うラベル（`error` と `ng`）や言い回しの違うコメントは、人が読むための食い違いであって、どちらかが誤りという判定ではありません。ラベルか値があるとき、コメントは比べません。

> [!WARNING]
> 別の版の入力は分けるだけで、移しません。`docsvg annotate reanchor` で移してから突き合わせてください。版を混ぜると、同じ座標の違う文字を比べることになります。

> [!WARNING]
> しきい値はリポジトリの fixture だけで決めました。実際のモデルどうしの一致率や、ほかの種類の文書に合うしきい値は、ここでは測っていません。モデルは使っていません。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md)：サイドカー、セレクタ、解決、オーバーレイ、再アンカー。
- [根拠つき回答の検証](grounded-answers.md)：突き合わせる前に照合する、引用つきの主張。
- [注釈セッション](sessions.md)：レビュー待ちと人の決定。
- [機能の一覧](capabilities.md)：各ランタイムの `annotation_compare` 操作。
