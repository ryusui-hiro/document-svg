# 点検レシピ

点検レシピは、誰かが一度実演した点検（値を探し、単位ごと読み、上限と比べ、外れたものに注釈を付ける）を型付きの JSON として残し、`docsvg recipe` が同じ種類の別の文書でモデルを使わずに繰り返します。

同じ様式・報告書・表を何度も点検するときに使います。たとえばポンプ点検報告書を仕様表と照らし合わせる、納品書を発注書と照らし合わせる、といった場面です。読んだ値にはすべて読み取り元の要素が付き、提案した注釈はすべて人が採用・却下するまで待ちます。同じ取り決めが Rust（`document_svg::sdk::recipe`）、Node.js、WebAssembly、MCP サーバーにあります。

## 始める前に {#before}

- 2.3.0 より新しい `docsvg` が `PATH` に入っていること。[インストール](installation.md#cli)を見てください。
- docsvg が変換できる文書と、その[アンカーと注釈](annotations.md)。レシピの提案は、サイドカーに入る普通の注釈です。
- レシピ。`tests/fixtures/recipe/recipes/pump-inspection.recipe.json` が完全な例で、試すための自作の文書も同じフォルダーにあります。

## レシピを実行する {#run}

```bash
docsvg recipe validate pump.recipe.json
docsvg recipe plan pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --output run.json
docsvg recipe dry-run pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --annotations notes.json
docsvg recipe apply run.json --annotations notes.json --doc report=report-b.pdf --doc spec=spec.xlsx
```

```text
acme-pump-inspection revision 2: 0 error(s), 0 warning(s)
run-86626b6496664197 planned: 5 target(s), 5 resolved, 1 finding(s), 1 proposal(s)
completed: 1 applied, 0 already there, 0 unchanged, 0 as conflicting candidates, 0 refused, 0 pending; sidecar revision 1
```

3 つの段階は別々に使えます。

1. **検証**（validate）は、何かを実行する前にレシピを確かめます。スキーマ、ステップの種類、ステップ間の参照、値の型、単位、上限、与えた変数です。
2. **計画**（plan、または dry-run）は文書を読むだけで何も変えません。結果は実行記録（`schemas/1.0/recipe-run.schema.json`）で、読んだ文書と表示の版、各対象の `resolved`・`missing`・`ambiguous`（候補付き）・`unsupported`、各ステップの型付きの値と根拠、所見、提案する注釈とその操作 ID が入ります。`dry-run` はさらに、適用したら何が追加・更新され、何が人の注釈の隣に置かれるかを示します。
3. **適用**（apply）は、文書とサイドカーが計画時の版のままであることを確かめてから、呼び出し側が許す範囲（`--allow add,update,conflict`、`--max-operations`）で提案をサイドカーに書き込みます。

終了ステータスは、有効・計画済み・適用済み・再現できたときが 0、無効・停止・対象外・未決定・拒否・相違のときが 1 です。

## レシピを書く {#write}

```json
{
  "schemaVersion": "1.0",
  "recipeId": "acme-pump-inspection",
  "revision": 2,
  "confirmation": {"status": "confirmed", "by": "inspection-lead"},
  "documents": [
    {"role": "report", "family": "acme-pump-inspection-report", "formats": ["pdf"],
     "markers": {"all": ["ACME Pump Inspection Report", "Form IR-7"]}, "annotate": true},
    {"role": "spec", "family": "acme-pump-specification", "formats": ["xlsx"]}
  ],
  "requiredItems": ["model", "pressure"],
  "steps": [
    {"id": "model", "type": "extract", "as": "string",
     "target": {"by": "label", "label": "Model No.", "value": "auto"}},
    {"id": "pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "label", "label": "Discharge pressure", "under": "Measurements"}},
    {"id": "spec-pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "column", "document": "spec", "column": "Max pressure",
                "row": {"column": "Model", "equals": {"step": "model"}}}},
    {"id": "pressure-kpa", "type": "convert_unit", "input": {"step": "pressure"}, "to": "kPa"},
    {"id": "limit-kpa", "type": "convert_unit", "input": {"step": "spec-pressure"}, "to": "kPa"},
    {"id": "pressure-ok", "type": "assert", "left": {"step": "pressure-kpa"}, "op": "le", "right": {"step": "limit-kpa"}},
    {"id": "flag-pressure", "type": "propose_annotation", "when": {"step": "pressure-ok", "outcome": "fail"},
     "on": "pressure", "body": {"label": "over-limit", "comment": "{pressure-kpa} is above {limit-kpa}"}}
  ]
}
```

| ステップ | すること |
| --- | --- |
| `query` | 要素を探します。 |
| `extract` | 対象から、または query が見つけた要素（`from`）から `string`・`number`・`quantity`・`boolean` を読みます。 |
| `convert_unit` | 量を同じ次元の別の単位に換算します（圧力、温度、長さ、質量、時間、電圧、電流、電力、周波数、回転数、流量、比率）。 |
| `compare`、`assert` | `eq`・`ne`・`lt`・`le`・`gt`・`ge`。`tolerance` も指定できます。`assert` が成り立たないと所見になります。 |
| `propose_annotation` | query か extract の要素に注釈を提案します。`{step}` の置き換えで値を入れ、読んだ要素を根拠に付けます。 |
| `external` | エンジンの外（モデル、人、サービス）で下す判断。[モデルの判断](#external)を見てください。 |

対象は、実演でクリックした位置ではなく、文書に書いてあることで指定します。`by: "label"`（コロンの後、ラベルの右、または下の値。見出しの `under`、`page`、ページに対する割合で表した `within` で絞れます）、`by: "column"`（キーの列がある値を持つ行の、見出しの下のセル）、`by: "text"`、`by: "source"`（セルや図形への参照。参照が 1 つの要素を指す形式だけ）、`by: "element"`（要素 ID。取り出した文書でしか通用せず、検証で警告が出ます）です。

量の単位は値（`0.38 MPa`）から、なければラベルや列見出しの括弧（`Max pressure (MPa)`）から、それもなければ `defaultUnit` から読みます。値と見出しの単位が食い違うとステップは `unknown` のままで、どちらかを推測しません。比較は換算しません。`450 kPa` と `0.42 MPa` の比較は、単位がわかっていれば検証で拒否され、読み取って初めてわかる場合は `unknown` になります。どの単位で比べるかは `convert_unit` ステップで指定します。

## 例外と反例 {#exceptions}

```json
"exceptions": [
  {"id": "void-form", "kind": "exception", "status": "active", "sinceRevision": 1,
   "when": {"documentText": "VOID"}, "effect": "not_applicable", "note": "Voided forms are not inspected."},
  {"id": "draft-stamp", "kind": "counter_example", "status": "deprecated", "sinceRevision": 1, "deprecatedInRevision": 2,
   "when": {"documentText": "DRAFT"}, "effect": "not_applicable", "note": "Drafts are inspected since revision 2."}
]
```

条件は `documentText`、ステップの `status`、ステップの値（`{"step", "op", "value", "unit"}`）、そして `all`・`any`・`not` です。効果は `not_applicable`（実行は何も提案せず理由を示す）、`skip_steps`、`needs_review`（すべての提案がレビュー待ち）です。廃止したルールは、廃止した版とともに残り、評価はされません。ある場合がいつから数えられなくなったかがレシピの履歴に残ります。

別の種類の文書（別の形式、または役割の `markers` がない文書）は、どのステップも実行する前に `not_applicable` になります。

## モデルの判断 {#external}

`type: "external"` のステップは、所見が通常のものかどうかのように、エンジンが決めないことを尋ねます。エンジンはモデルを呼びません。問いを実行記録に書き（`pendingExternal`。入力とその `inputsDigest` 付き）、答えが返るまで実行は `blocked` です。

```bash
docsvg recipe plan remarks.recipe.json --doc report.pdf --external answers.json --output run.json
```

```json
[{"stepId": "severity", "capability": "classify-remark", "modelId": "classifier-2026-11", "provider": "your-service",
  "inputsDigest": "sha256:49bb…", "observation": "inferred", "output": "attention"}]
```

答えは、与えた入力に対してだけ使われ（ダイジェストが一致すること）、宣言した型でなければならず、モデル、答えが文書で `observed`（観察した）か `inferred`（推論した）か、出力を記録します。推論した答えを受け入れるのは `allowInferred` を付けたステップだけです。実行記録は答えを残すので、`docsvg recipe replay run.json remarks.recipe.json --doc report.pdf` は聞き直さずに再現します。Rust からは `ExternalExecutor` が計画中に答えられます。新しく得た答えは新しい実行 ID になり、保存した答えを使った実行とは別の履歴になります。

## 実行、再送、衝突 {#runs}

- 実行 ID はレシピのダイジェスト、文書の版、変数、外部の答えから導きます。同じ依頼は同じ実行で、操作 ID も同じです。名前を付けるときは `--run-id` を使います。
- 同じ実行をもう一度適用しても、途中で止まった後に再開しても、サイドカーにすでにあるものを見つけて二重には書きません。`--max-operations` で N 件で止め、もう一度 `apply` すると記録した進み具合から続けます。
- 文書や表示（rendition）が変わったとき、計画の後に誰かがサイドカーを変えたときは、適用は計画全体を拒否します（`stale_document`、`stale_annotations`）。計画し直してください。
- 提案は、人が作ったものや決めたものを上書きしません。同じ ID や同じ要素への提案は、その隣に `conflictsWith` 付きの候補として追加され、レビュー待ちになります。
- ドライランは元文書もサイドカーも変えません。`--annotations` なしで作った計画は、後のサイドカーの変更を見られません。同じサイドカーを他の人も編集するときは指定してください。

## レシピを共有する {#share}

```bash
docsvg recipe export pump.package.json --output shared.json
```

パッケージ（`kind: "document-svg/recipe-package"`）は、レシピと、それを学んだ実演を分けて持ちます。`--with-demonstrations` なしで書き出すと、実演には ID、操作の数、文書の役割と元文書のハッシュだけが残ります。文書 ID、ファイル名、要素 ID、ポインターの座標、値は出ていきません。

**互換性。** レシピは `schemaVersion` 1.x です。読み手は、知らないフィールドやステップの種類を持つレシピを無視せずに拒否します（`unsupported_step`、`invalid_recipe`）。条件を読み飛ばすと適用される内容が変わるからです。作成側のデータは `extensions` に入れます。新しいマイナー版は警告付きで読み、別のメジャー版は拒否します。実行記録は逆で、1.x の読み手は知らないフィールドを無視します。機能表では操作 `recipes` として載ります。MCP サーバーは検証と計画だけを行うので、適用はコマンドラインかバインディングで行います。

## 計測する {#measure}

```bash
docsvg recipe metrics runs/*.json --expectations expected.json --annotations notes.json
```

完了率（必須の対象をすべて解決し、すべての assert を決められた、対象となる実行の割合）、対象の未解決率、期待した対象との比較による誤った対象と誤った対象への適用、人が提案を修正・却下したレビューの回数です。`tests/fixtures/recipe` には、成功、項目の欠落、同じラベルの候補が 2 つ、別の単位、別の様式、実演していない文書のすべての場合の自作の様式があります。

## コードとエージェントから {#api}

```js
const { indexDocument, planRecipe, applyRecipe } = require('document-svg')
const documents = { report: await indexDocument('report.pdf'), spec: await indexDocument('spec.xlsx') }
const run = planRecipe(recipe, documents, { annotations: notes })
const { annotations, report } = applyRecipe(run, notes, documents)
```

- **Rust:** `document_svg::sdk::recipe::{validate_value, plan, dry_run, apply, replay, export_package, measure}`。別の文書モデルには `DocumentAdapter` トレイト、モデルのステップには `ExternalExecutor` を使います。
- **Node.js:** `validateRecipe`、`planRecipe`、`dryRunRecipe`、`applyRecipe`、`replayRecipe`、`exportRecipe`、`recipeMetrics`。
- **WebAssembly:** 同じものをスネークケースで。
- **MCP:** `validate_recipe` と `plan_recipe`（ドライラン）。サーバーの `--root` のフォルダーの中だけです。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **`ambiguous` は実行を止めます。** 別々の見出しの下に `Discharge pressure` が 2 つあると、対象は候補 2 つ付きの `ambiguous` になります。必須の項目が `ambiguous` か `missing` だと実行は止まり、何も提案しません。`under`、`page`、`within` で対象を絞ってください。

> [!WARNING]
> **計画と適用は同じ変換設定で。** 要素 ID は 1 つの rendition のものです。docsvg の版や設定が違うと `renditionId` が変わり、適用は計画を古いものとして拒否します。

> [!WARNING]
> **エンジンが確かめるのは手順で、結論ではありません。** 計画済みの実行は、文書に何が書いてあり、それがどう比べられたかを示します。上限が正しいかどうかは、レシピを確定する人が判断します。

> [!WARNING]
> **外部の答えはモデルの根拠で、文書の根拠ではありません。** `inferred` の答えはページから読んだものではありません。観察した答えが必要な場面では `allowInferred` を付けないでください。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md)：レシピが書き込むサイドカー、セレクター、レビューの状態。
- [コマンドライン](cli.md)：`docsvg` のすべてのサブコマンド。
- [AI プロンプト向けの SVG](ai.md)：MCP サーバーとほかのエージェント向けツール。
- [Node.js](node.md)：これらの関数が入っている Node.js パッケージ。
