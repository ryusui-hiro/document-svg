# 改善の目標と成績表

`docsvg goal score` は、人が書いた目標ファイルに照らして 1 つの変更を採点します。目標のコーパスを既定のオプションで変換し、警告を種類ごとに数え、ページを参照画像と比べ、kernel-eval の比較を実行し、docsvg 自身の安全上の上限を読み取ったうえで、基準の成績表と比べてすべての値を `improved`（改善）、`unchanged`（不変）、`worse`（悪化）に分けます。どの項目でも 1 つ悪化すれば、変更全体が不合格です。長時間動くエージェント（たとえば Persistent mode で何時間も作業するもの）は、変更のたびにこれを呼び、合格した変更だけを残せます。

成績表には時刻、絶対パス、ホスト名など手元の環境に依存する値を入れません。同じ目標ファイル、ファイル、ビルド、オプションからは同じバイト列ができます。docsvg は目標に書かれたコマンドを実行せず、モデルも呼びません。テストの結果と変更にかかったトークン数は、呼び出し側が報告したとおりに記録し、docsvg が測ったり推定したりすることはありません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- コーパスと同じ場所に置いた目標ファイル。中のパスはすべて目標ファイルからの相対パスで、そのフォルダーの外を指してはいけません。`docsvg goal schema` で JSON Schema を表示できます。リポジトリの [`schemas/improvement-goal-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/improvement-goal-1.0.schema.json) と同じものです。
- コーパスには公開サンプルか自分で作ったファイルだけを入れてください。エージェントが読んだものはモデルに送られることがあります。社外秘の文書は入れないでください。

## 変更を採点する {#quick}

リポジトリの合成の目標 `tests/fixtures/goal/goal.json` は、小さな draw.io のフローにある 2 つのライブラリ図形（ステンシルがないとプレースホルダーになる）を描くことを求め、CSV の表の出力、曲線分割の kernel、安全上の上限を悪化させないことを条件にしています。

```bash
mkdir -p cards
# 1. 最初の成績表が基準になる。すべての値は new として記録される
docsvg goal score tests/fixtures/goal/goal.json --label base --output cards/0000.json

# 2. 変更のあと: ビルドし直し、必須のチェックを自分で実行してから採点する
cargo test --workspace && result=passed || result=failed
# API が報告したこの変更のトークン数があれば --tokens N で渡す
docsvg goal score tests/fixtures/goal/goal.json --baseline cards/0000.json \
  --label "$(git rev-parse --short HEAD)" --check unit-tests=$result \
  --output cards/0001.json

# 3. 動いた値を Markdown で。PR の下書きに使う
docsvg goal table cards/0001.json

# 4. 推移と、止めるべきかどうか
docsvg goal history tests/fixtures/goal/goal.json cards/*.json
```

最初のコマンドは成績表を出力し、標準エラー出力に次を表示します。

```text
baseline: 0 improved, 0 unchanged, 0 worse, 4 new
  no baseline: every value is recorded as the first measurement
```

`--tokens` には、その変更について自分で数えた値を渡します（[費用を測って記録する](#cost)を参照）。わからないときは省きます。終了ステータスは、`baseline`、`accepted`、`no_change` なら 0、`rejected`、`incomplete` なら 1、目標・ファイル・基準が拒否されたときは 3 で、このときは何も測りません。

## 目標ファイル {#goal}

```json
{
  "format": "document-svg/improvement-goal",
  "version": "1.0",
  "id": "drawio-library-shapes",
  "items": [
    {"id": "flow-drawio", "kind": "conversion", "role": "target",
     "input": "corpus/flow.drawio",
     "references": [{"page": 1, "png": "refs/flow-1.png"}],
     "warning_kinds": [{"id": "library_shape", "contains": "comes from a shape library"}],
     "done_when": {"max_warnings": 0, "min_structure": 0.99}},
    {"id": "parts-csv", "kind": "conversion", "role": "guard",
     "input": "corpus/parts.csv", "unchanged_output": true},
    {"id": "flatten", "kind": "kernel_eval", "role": "guard", "plan": "kernel/plan.json",
     "base_kernel": "flatten.adaptive@1", "candidate_kernel": "flatten.adaptive@1"},
    {"id": "limits", "kind": "safety_limits", "role": "guard"}
  ],
  "required_checks": [{"id": "unit-tests", "description": "cargo test --workspace, run by the caller"}],
  "stop": {"max_changes": 20, "max_consecutive_rejections": 3, "max_tokens": 2000000}
}
```

| 項目の種類 | 指定するもの | 測るもの |
|---|---|---|
| `conversion` | `input`。任意で `sha256`（入力はこの版でなければならない）、`references`（ページごとの PNG か JPEG）、`warning_kinds`、`unchanged_output`、`similarity_tolerance`、`done_when` | 既定のオプションでの変換。状態、元の形式、ページ数、警告の総数と種類ごとの数、ページの SHA-256、参照画像ごとの画素・構造（SSIM）・輪郭・不透明度 |
| `kernel_eval` | `plan`。`ID@VERSION` 形式の `base_kernel` と `candidate_kernel`。任意で `sha256` と `base_report`（基準のコミットで `docsvg kernel-eval run` が書いたレポート） | このビルドで実行した計画と、候補と基準の `kernel-eval compare`（品質優先） |
| `safety_limits` | ほかに何も指定しない。常に guard | すべてのランタイムのすべての上限（既定値と最大値）と、フォントのアウトラインや draw.io のソースを出力に入れないための既定値 |

`role` は `target`（改善を目指す）か `guard`（悪化させてはいけない）です。どちらも悪化すれば変更は不合格です。違いは、目標の達成に必要なのが target の達成だけという点です。警告は、`contains` の文字列を含む最初の種類に数え、どれにも当たらなければ `other` に数えます。

## 測るものと判定 {#metrics}

| 規則 | 指標 | 悪化とするとき |
|---|---|---|
| `lower_is_better` | `warnings.total`、`warnings.<kind>`、`warnings.other` | 数が増えた |
| `higher_is_better` | `page.N.pixels`、`page.N.structure`、`page.N.edges`、`page.N.alpha` | `similarity_tolerance` を超えて下がった。ページがなければ `null` で、最悪の値として扱う |
| `must_not_change` | `source_format`、`pages`、`unchanged_output` のときの `output.sha256`、プライバシーに関わる既定値 | 少しでも変わった |
| `must_not_increase` | すべての上限 | 上げられた、または上限のあったものが無制限になった。下げた場合は `changed` で、改善にはならない |
| `conversion_status` | `conversion.status` | `ok` が `failed` になった |
| `kernel_eval_status` | `kernel_eval.status` | `rejected` か `refused` である（基準の有無を問わない）、または `accepted` から `no_change` に下がった |
| `recorded` | `unchanged_output` でないときの `output.sha256`、kernel-eval の組ごとの判定、レポートのダイジェスト | 判定しない。表示するだけ |

数値は小数点以下 6 桁に丸めます。項目は、指標が 1 つでも悪化すれば `worse`、1 つ以上が改善して悪化がなければ `improved`、それ以外は `unchanged`、基準にない項目は `new` です。成績表の `status` は次のとおりです。

- `rejected`: 悪化した項目がある、または必須のチェックが失敗した。ある形式が良くなって別の形式が悪くなった変更は不合格です。`kernel-eval compare` が不合格にする kernel の候補、たとえば品質を落としたぶん安くなっただけの候補も不合格です。
- `baseline`: 基準が渡されず、失敗もない。
- `incomplete`: 悪化はないが、必須のチェックが報告されていない。
- `accepted`: 1 つ以上の項目が改善し、悪化はない。
- `no_change`: 何も動いていない。

`done` は、`done_when` を持つすべての target（と、`accepted` で達成となるすべての `kernel_eval` の target）が達成されたとき true です。変換の target は、警告が `max_warnings` 以下で、参照画像のあるすべてのページが `min_pixels`、`min_structure`、`min_edges` に届いたときに達成です。

## 必須のチェック {#checks}

目標にはチェックを id で並べます（`required_checks`）。説明は人のためのものです。docsvg はそれを実行しません。目標ファイルはデータであり、コマンドを書ける欄があれば、目標を編集できる人が採点する機械で何でも実行できてしまうからです。チェックは自分で（またはエージェントに）実行させ、結果を `--check ID=passed` か `--check ID=failed` で渡します。渡さなかったチェックは `not_reported` になり、変更はよくても `incomplete` です。知らない id やほかの状態は拒否します。成績表のチェックにはすべて `"reported_by": "caller"` と書かれます。

## 長時間の作業での約束 {#agreement}

目標と一緒に、次の約束をプロンプトか `AGENTS.md` でエージェントに渡してください。

1. 専用のブランチで作業する。`main` への push、マージ、force push はしない。レビューとマージは人が行う。
2. 目標ファイル、コーパス、参照画像、kernel の計画を編集しない。変わった目標ファイルは基準として拒否され（`goal_mismatch`）、変わったコーパスのファイルも拒否されます（`input_changed`）。目標そのものにファイルを固定したいときは `sha256` も書いてください。
3. 変更のたびに、最後に残した成績表（基準、その後は最後の `accepted`）と比べて採点し、成績表を変更と一緒にコミットする（たとえば `cards/NNNN.json`）。不合格の変更はブランチに残さない。不合格の成績表は残し、試したことが履歴に見えるようにする。
4. `docsvg goal history` が `"stop": true` を返したら、または自分で決めた期限が来たら止める（docsvg は時計を読みません）。
5. 最後に PR の下書きを作り、説明に最初の成績表と比べた最後の成績表の `docsvg goal table` と、履歴の集計を入れる。
6. 作業コピーの外に影響する操作（push、PR、メッセージ、ツールによる書き込み）の前に、その呼び出しの `call_id` と結果を先に記録する。[Responses API のガイド](responses-api.md#call-log)の `--call-log` と同じく、同じ要求が再送されても 2 回実行しないためです。

## 費用を測って記録する {#cost}

`cost.tokens` は `--tokens` で渡した数です。docsvg はトークンを数えも推定もしません。その変更に取り組んだ要求について、モデルの API が報告した値を使ってください。不合格になった試みも含めます。OpenAI Responses API なら、各応答の `usage`（`input_tokens` と、推論トークンを含む `output_tokens`）です。1 つの変更の応答を自分で合計して渡します。値がないときは `--tokens` を省きます。履歴はその段階を推測せず、`steps_without_tokens` に数えます。

`cost.tokens_per_improvement` は、報告されたトークン数を、合格した変更が改善した項目の数で割った値です。`docsvg goal history` は不合格の段階も含めたすべての段階のトークンを合計し、合格した変更の改善数で割ります。改善 1 件にそれだけ払う価値があるかを判断するための数字です。料金はプランや effort の設定で違い、変わることもあるので、目標に数字として書かず、実際に払ったトークン単価を履歴と一緒に残してください。測っていない費用を断定しないでください。

## 履歴と停止 {#history}

`docsvg goal history GOAL CARD...` は、成績表を採点した順に読み、次を出力します。

- `steps`: 状態、改善・悪化した項目の数、`done`、報告されたトークン数、`chained`（その段階が、直前に残した成績表と比べられていれば true）。
- `trends`: 段階ごとの各項目の判定。
- `totals`: 変更・合格・不合格・変化なし・未完了の数、改善数、トークン数、トークンの報告がない段階の数、改善 1 件あたりのトークン数。
- `stop`: 最後に残した成績表が `done` のとき（`when_done` が false でなければ）、または `max_changes`、`max_consecutive_rejections`、`max_tokens` に達したとき、理由とともに true。

別の目標ファイルの成績表は拒否します。

## 確かめていないこと {#unverified}

- ホストされたエージェントが、コーパスのどこまでをモデルに送るか。公開サンプルと合成の fixture から始めてください。
- 長時間のモードを途中で止める方法と、トークンの上限が守られるかどうか。`max_tokens` と `max_consecutive_rejections` を自分のブレーキとして使い、発動したら提供元の側で実行を取り消してください。
- バックグラウンド実行が始まるまでの待ち時間と、それが期限にどう数えられるか。
- 類似度が人の見た目と一致するかどうか。このビルドで描いた図と参照画像を比べているだけです。

## 注意点 {#pitfalls}

> [!WARNING]
> `unchanged_output` の guard は、意図した変更も含めて、その出力へのすべての変更を不合格にします。出力を変えるのが目的の変更では、人が目標を更新して基準を採点し直してください。エージェントにはさせないでください。

> [!WARNING]
> チェックの結果とトークン数は報告どおりに受け取ります。成績表が示すのは docsvg が測ったことであり、テストが本当に実行されたことではありません。マージの前に CI でも実行してください。

> [!WARNING]
> 類似度は、手元のビルドで描いた図で測ります。システムフォントで描く文字は別の機械では違って描かれることがあります。参照するページには文字を入れないか、基準と変更を同じ機械で採点してください。

> [!WARNING]
> kernel のコストは `docsvg kernel-eval` の抽象的な数で、CPU 上の時間ではありません。[kernel の品質とコスト](kernel-eval.md)を参照してください。

## 関連ページ {#related}

- [公開資料で変換の不具合を探す](scout.md): 目標で直すべきものを見つける。
- [kernel の品質とコスト](kernel-eval.md): `kernel_eval` の項目が使う計画と品質優先の比較。
- [OpenAI Responses API から docsvg のツールを使う](responses-api.md): 自分のアプリから docsvg を動かす方法と呼び出しログ。
- [変換レポートの読み方](reports.md): `conversion.json` とその警告の意味。
- [CI と GitHub Actions](ci.md): 同じチェックをワークフローで実行する。
