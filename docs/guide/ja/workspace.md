# 推論のための視覚ワークスペース

`docsvg workspace` は、モデル・人・ルールが型付きの幾何操作で変更する 1 ページのシーンを保持し、重なり・余白・距離・角度を正確に計測し、すべての変更を記録して再現できるようにします。

発想の元は、マルチモーダルモデルが推論しながら図を描く [Visual Sketchpad（NeurIPS 2024）](https://papers.neurips.cc/paper_files/paper/2024/hash/fb82011040977c7712409fbdb5456647-Abstract-Conference.html) です。ここでの図は、矩形・テキスト・線・グループ・コネクターからなる[ビジュアル仕様](compose.md)のシーンです。モデルが操作を提案し、docsvg がそれを適用して結果を描き、描かれた輪郭から幾何の問いに答えます。計測値を画像から推し量ることはありません。docsvg はモデルを呼び出しませんし、このページは論文の結果を docsvg で達成したとは主張しません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- 出発点のシーン：ビジュアル仕様のファイル（[ビジュアル仕様から図を作る](compose.md)を参照）か、キャンバスの大きさだけ。
- `docsvg workspace schema` で JSON Schema を表示できます。リポジトリの [`schemas/workspace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/workspace-1.0.schema.json) と同じもので、ワークスペース文書、呼び出し、操作、クエリ、課題、エージェントのターンを定義しています。

## ワークスペースを作って変更する {#start}

<!-- tabs -->
### コマンドライン

```bash
docsvg workspace init sheet.scene.json --task sheet.task.json --output plan.json
docsvg workspace apply plan.json call.json
docsvg workspace query plan.json queries.json
docsvg workspace render plan.json --output plan.svg --png plan.png --region 0,0,240,180
```

### Rust

```rust
use document_svg::workspace::{parse_request, Workspace};

let workspace = Workspace::from_scene_json(&scene_json, None).map_err(|d| d[0].to_string())?;
let call = parse_request(r#"{"expected_revision": 0, "units": "px", "actor": "ai",
    "ops": [{"op": "move_to", "id": "a", "x": 60, "y": 50}]}"#).map_err(|d| d[0].to_string())?;
let applied = workspace.apply(&call)?;
println!("revision {}: {:?}", applied.revision, applied.diff.changed);
```
<!-- /tabs -->

`call.json` は 1 回の呼び出しです。どの revision を見て作ったか、数値の単位、誰の変更か、そして操作の列を書きます。操作は順に適用され、すべて成功するか、何も変わらないかのどちらかです。

```json
{
  "expected_revision": 0,
  "units": "px",
  "actor": "ai",
  "author": "planner-v1",
  "ops": [
    {"op": "move_to", "id": "a", "x": 60, "y": 50},
    {"op": "add_line", "id": "guide", "from": [40, 80], "to": [440, 80], "style": {"stroke_dash": [4, 2]}},
    {"op": "note", "text": "a は補助線にそろっている", "about": ["a", "guide"]}
  ]
}
```

`apply` はワークスペースを書き戻し（`--output` があればそこへ書き）、新しい revision、要素 ID ごとの差分（追加・削除・変更。変更は変わった項目と前後の枠）、レイアウトの警告、課題のレポートを表示します。

## 操作 {#operations}

座標はシーンの単位によるキャンバス座標で、原点は左上、y は下向きです。グループの中の要素も同じで、シーンが保持するグループ相対の配置への換算は docsvg が行います。

| 操作 | 内容 |
|---|---|
| `add_rect`、`add_text` | 矩形（ラベルは任意）やテキストを追加する。`parent` でグループの中へ |
| `add_line` | 2 点を結ぶ直線を追加する。補助線などに |
| `connect` | 2 つの要素をつなぐコネクターを追加する。要素が動くとついてくる |
| `group`、`ungroup` | 兄弟要素を見えないグループにまとめる、またはほどく。キャンバス上では何も動かない |
| `move_by`、`move_to`、`resize` | 要素（グループなら中身ごと）を動かす、または大きさを変える |
| `remove` | 要素を子ごと削除し、それを指すコネクターと関係も削除する |
| `set_text`、`set_style` | ラベルを変える、スタイルの項目を重ねる |
| `snapshot`、`restore` | シーンに名前を付けて保存する、保存したシーンを現在に戻す |
| `set_task`、`note` | 課題を設定・解除する。所見やモデルの判断を書き残す。実行者と一緒に保存され、計測値としては扱われない |

これ以外は実行されません。呼び出しはこれらの操作に照らして検査される JSON で、シーンにも呼び出しにもコードを含めることはできません。

## revision と競合 {#revisions}

受け付けた呼び出しごとに `revision` が 1 つ上がり、実行者（`manual`、`ai`、`imported`、`rule`）、操作、結果のシーンの SHA-256 がログに追加されます。`expected_revision` が現在の revision と違う呼び出しは拒否され、何も変わりません。

```text
conflict: the call was made on revision 0, but the workspace is at revision 1
- revision 1 by Manual: move_to on b
Nothing was changed. Read the workspace again and make the call on revision 1.
```

人とモデルが 1 つのシーンを共有できるのはこのためです。人がブラウザで動かしたものを、それを見ていないモデルが上書きすることはありません。モデルはワークスペースを読み直し、現在の revision から続けます。`docsvg workspace apply` は競合なら終了コード 3、呼び出しが不正なら 1 で終わり、書き込む直前にもファイルの revision を確認します。

## 推測せずに計測する {#queries}

`docsvg workspace query plan.json queries.json` は、クエリの JSON 配列に描かれた幾何から答えます。

| クエリ | 答え |
|---|---|
| `bbox` | キャンバス上の要素の枠 |
| `distance` | 2 つの輪郭の最短距離と最も近い点。接していれば 0 |
| `intersect` | `disjoint`、`touching`、`overlapping`、`crossing`、`contains`、`within`、`equal`。矩形どうしなら共通部分の枠と面積、線どうしなら交点 |
| `contains` | 一方がもう一方を含むか、各辺の余白（はみ出した側は負） |
| `angle` | 2 本の直線のなす角、鋭角、延長線の交点 |
| `length`、`area` | 線や経路の長さ、輪郭の周長、面積 |
| `connected` | コネクターや関係をたどって一方から他方へ行けるか、その経路 |
| `overlaps` | 指定した ID、またはシーン全体で重なっている組。求めれば接している組も |
| `elements` | 枠が領域にかかる要素を `limit` 件ずつ |
| `task` | 課題のレポート |

答えには `source: "computed"`、シーンの `units`、`exactness` が付きます。

- `exact`：矩形、画像（枠）、ひし形、直線と折れ線、コネクターの経路。
- `approximate`：楕円（64 角形で近似。面積は正確）、角丸（枠で近似）、曲線や複数部分のパス（外接矩形）、テキスト（字形ではなく文字枠）、グループ（外接枠）。`reasons` に理由が書かれます。
- `unknown`：曲線の角度のように答えられないクエリ。エラーが付きます。

辺は `tolerance`（既定 0.001 単位）以内なら接しているとみなします。枠は 1/1000 単位で保持されるので、それより細かい許容誤差には意味がありません。

## 台紙への配置課題 {#task}

最初の課題は、矩形を台紙に並べることです。

```json
{"kind": "place_on_sheet", "sheet": "sheet", "items": ["a", "b", "c"], "margin": 10, "gap": 5}
```

レポートには、部品ごとに台紙の内側にあるかと各辺の余白、はみ出した部品（`outside`）、辺に `margin` より近い部品、重なっている組と共通面積、`gap` より近い組、存在しない ID が並びます。`solved` はこれらが 1 つもないときだけ true です。辺が接しているだけなら重なりではありませんが、正の `gap` より近いことになります。

## スナップショット、分岐、再現 {#history}

- `snapshot` と `restore` は、1 つのワークスペースの中で名前付きの状態を保存し、戻します。戻したときの差分には、戻ってきたものと消えたものが出ます。
- `docsvg workspace fork plan.json --snapshot plan-a --output plan-b.json` は、スナップショット（または現在のシーン）からログを始める新しいワークスペースを作り、別案を並べて試せるようにします。`base.forked_from` に出どころが残ります。
- `docsvg workspace replay plan.json` はログを基点から適用し直し、各呼び出しが記録どおりのシーンになるか、最後に同じ状態・バイト単位で同じ SVG になるかを確かめます。ワークスペースの外でシーンを書き換えると、ログと合わなくなるため読み込み時に拒否されます。その場合は分岐させて新しいログを始めてください。

## モデルに見せるビュー {#views}

`docsvg workspace render` は SVG（各要素は要素 ID を `id` に持つ `<g>`）と、必要なら PNG を書き、構造を表示します。構造は revision、枠が領域にかかる要素（枠、線の点、exactness）、課題のレポートです。`--region X,Y,W,H` で切り抜き、`--limit` で一覧の件数を抑えます。切り詰めたときは `truncated` と総数が付きます。MCP と Rust では、SVG が 2 MiB を超えるとビューから外し、その理由を書きます。

上限：1 回の呼び出しで操作 200 個、クエリ 100 個、ログ 10,000 件（超えたら分岐）、スナップショット 64 個、メモ 1,000 件、一覧 1,000 要素、重なりの組 1,000 組、ワークスペースファイル 32 MiB。ほかにビジュアル仕様自体の要素数・入れ子・文字数の上限があります。

## エージェントと評価 {#agents}

docsvg はモデルを呼び出しません。アプリはモデルを `WorkspaceAgent` トレイトの後ろに置きます。各ターンで `Observation`（revision、課題、ビュー、前のターンの呼び出し結果）を受け取り、ツール呼び出し（`apply` か `query`）、終わったと考えているか、計測した使用量を返します。`run_agent` は呼び出しを適用し、ターンごとに docsvg 自身の幾何で課題を確かめ、解けた・エージェントが終えた・上限に達した時点で止まります。

`FakeAgent` はターンのリストから答えるので、テストと CI はモデルもキーもダウンロードもなしで回ります。同じリストをファイルにすればコマンドラインからも動かせます。

```bash
docsvg workspace run plan.json --turns turns.json --observe structure
```

`--observe` で、同じ課題で比べる 3 つの条件から 1 つを選びます。

| 条件 | エージェントに見せるもの | クエリ |
|---|---|---|
| `structure` | 描画なし：要素一覧、課題のレポート、クエリの答え | 答える |
| `image` | 描画だけ | 拒否し `not_allowed` として数える |
| `image_and_structure` | 描画、要素一覧、レポート、クエリの答え | 答える |

レポートには、`solved`（エージェントの申告ではなく docsvg の判定）、止まった理由、ターン数、呼び出し数、適用・拒否・競合の数、クエリ数、revision、経過時間、使用量の合計（アプリが報告した入出力トークンと費用）が入ります。

実際のモデルを使う評価は任意で、CI の外で行います。条件を比べるには、同じ課題を同じモデル・同じ上限で各条件について何度か実行し、実行ごとに、解けたか、ターン数と呼び出し数、拒否・競合した呼び出し、時間、プロバイダーが請求したトークンと費用を記録します。モデル、プロンプトのバージョン、日付も結果と一緒に残してください。このリポジトリはそうした結果を達成済みとして報告しません。

## ブラウザと MCP {#browser}

WebAssembly パッケージは `workspace_apply(workspaceJson, callJson)`、`workspace_query`、`workspace_render`（SVG と構造）、`workspace_replay`、`workspace_schema` を提供します。ブラウザでの人の編集は、同じ revision に対する `actor: "manual"` の呼び出しになります。PNG はネイティブの描画でしか作れず、capability の表にもそう書かれています。

`docsvg mcp` は `workspace_render`（PNG か SVG と構造。読み取り専用）、`workspace_query`（読み取り専用）、`workspace_apply`（1 回の呼び出し。`path` ならサーバーのフォルダー内のファイルをその場で更新し、`workspace` なら新しい文書を返す）を提供します。

## 注意点 {#pitfalls}

> [!WARNING]
> 計測値の正確さは `exactness` が示すとおりです。楕円、角丸、曲線、テキスト、グループは代わりの形で測っています。ぎりぎりの配置を信じる前に `reasons` を読んでください。

> [!WARNING]
> テキストはフォントではなく固定の文字幅で配置されるので、文字枠はブラウザの描画と違うことがあります。テキストとの重なりは近似です。

> [!WARNING]
> 単位の違う呼び出しは換算されず拒否されます。座標はシーンの `units` で渡し、競合したら同じ呼び出しを繰り返さずに revision を読み直してください。

> [!WARNING]
> ファイルの中のシーンを手で書き換えるとログが壊れ、読み込み時に拒否されます。変更は呼び出しとして行うか、書き換えたシーンを新しいワークスペースに分岐させてください。

## 関連ページ {#related}

- [ビジュアル仕様から図を作る](compose.md)：シーンの形式と描き方。
- [アンカーと注釈](annotations.md)：変換した文書の要素 ID と座標空間。
- [AI プロンプト向けの SVG](ai.md)：MCP サーバーとほかのツール。
- [機能の一覧](capabilities.md)：ランタイムごとに使えるもの。
