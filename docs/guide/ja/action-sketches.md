# ロボット方策向けのアクションスケッチ

`docsvg sketch` は、人や vision-language-action モデルがカメラ画像の上に描いた矩形・点・矢印を、型と版を持つ契約として保ちます（RFC [#325](https://github.com/ryusui-hiro/document-svg/issues/325)）。検査し、編集できる SVG オーバーレイとして描き、手で直した SVG をパッチとして読み戻し、画像ピクセル・表示・文書ページの座標を混ぜずに行き来させ、Action-Sketcher のようにスケッチを読む方策向けに符号化します。

スケッチは一つの固定された観測の上の計画であり、ロボットへの指令ではありません。観測の ID と SHA-256、表示と viewport の版、計画の版、各部分を誰（何）が描いたか、人が確認したかを保ちます。物理座標は渡されたキャリブレーションからだけ求め、各位置について解決できたか、曖昧か、深度がないか、古いキャリブレーションに基づくかを示します。モデルは実行せず、ロボットには何も届きません。ここでの方策は記録された応答とフェイクのアダプタだけです。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- スケッチ。JSON Schema は [`schemas/robot-sketch-0.1.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/robot-sketch-0.1.schema.json) で、`docsvg sketch schema` でも出力できます。スケッチ、パッチ、記録、方策プロファイル、記録された方策の応答、キャリブレーション、受領証を記述します。0.1 版は提案であり、変わることがあります。
- リポジトリの自作フィクスチャ `tests/fixtures/action-sketch/`（置くカップ、上から拭くトレイ、失敗例、二つの記録）。`scripts/generate-action-sketch-fixtures.py` が書き出します。カメラ画像、モデル出力、データセットの標本は含みません。

## 検査、描画、編集、replay {#quick}

<!-- tabs -->
### コマンドライン

```bash
# スケッチと、デモの Action-Sketcher プロファイルが受け付けるものを検査する
docsvg sketch validate place-cup.sketch.json --profile

# 編集用オーバーレイ（メタデータにスケッチ入り）、方策用の画像、マニフェスト
docsvg sketch render place-cup.sketch.json --background frame.png --output out

# 手で直したオーバーレイを読み戻す: 型付きのパッチと適用後のスケッチ
docsvg sketch import out/overlay.svg --output edited.json --patch-output edit.json

# 現在の版に対して作られたパッチを適用する。別の版なら競合
docsvg sketch patch place-cup.sketch.json edit.json --output next.json

# 方策に渡すもの、記録された応答の意味
docsvg sketch encode place-cup.sketch.json
docsvg sketch decode place-cup.sketch.json response.json --output proposed.json

# 記録を再生し、各イベントの期待される結果を確かめる
docsvg sketch replay place-cup.recording.json
```

### Rust

```rust
use document_svg::action_sketch::{self, ValidateOptions};

let text = std::fs::read_to_string("place-cup.sketch.json")?;
let (sketch, report) = action_sketch::validate_text(&text, &ValidateOptions::default());
for issue in &report.issues {
    println!("{} {} {:?}", issue.code, issue.path, issue.primitive_id);
}
if let Some(sketch) = sketch {
    let overlay = action_sketch::render(&sketch, &Default::default())?;
    std::fs::write("overlay.svg", overlay.svg)?;
}
```
<!-- /tabs -->

`tests/fixtures/action-sketch/place-cup.recording.json` に `replay` を実行すると、イベントごとに 1 行を出力し、次のように終わります。

```text
 36 check-receipt    superseded plan_revised newer_observation
 37 policy-request   conflict
 ...
 42 check-receipt    stale calibration_changed newer_observation freshness_expired
place-cup-01: 42 events, 0 mismatches (profile action-sketcher-libero-demo@0.1-demo, clock recording-01)
```

`validate`、`patch`、`resolve`、`decode`、`replay` は、スケッチが不正、パッチが拒否、位置が解決できない、応答が拒否、イベントが一致しないときに終了コード 1、ファイルを読めないときに 2 を返します。

## スケッチ {#sketch}

| 部分 | 内容 |
|---|---|
| `sessionId`、`taskId`、`stepId`、`sketchId`、`planRevision` | どの計画か。受け入れた編集ごとに新しい版になり、`provenance.parentRevision` を持つ |
| `referenceObservationId`、`observation` | 計画の基になる固定フレーム。ID、カメラ、撮影時刻と時計の領域（`synced`、`unsynced`、`unknown`）、連番、大きさ、キャリブレーションの ID と版 |
| `source` | スケッチを描いたバイト列の `contentHash`。ファイル名は人のためのもので、元を特定しない |
| `display` | `displayAssetRevision`（何をどこに表示するか）、`viewportRevision`（ズーム、パン、デバイスピクセル比だけ）、`imageToView` とその元の `steps`（`crop`、`resize`、`letterbox`、`rotate`、`mirror`） |
| `space` | `image-pixel`（px）、`page-pt`（pt）、`drawing-unit`。原点は左上。物理座標系はスケッチの空間にならない |
| `primitives` | `box`（`xyxy`）、`point`（`xy`）、`translation-arrow`（`fromPointId`/`toPointId` または `from`/`to`）、`path`（`points`）、`rotation-cue`（中心、`axis`、`axisFrame`、`direction`）。それぞれ安定した `id`、`label`、`objectTrackId`、由来を持つ |
| `relations` | `part-of`、`move-to`、`avoid`、`inspect`。意味の層であり、形からは読み取らない |
| `intent` | `operation`、`targetRef`、`destinationRef`、`resolution`（`image-only` または `frame-resolved`）。指示文は表示して渡すだけで、指令ではない |
| `provenance`、`review` | `human-drawn`、`human-edit`、`model-proposed`、`imported-svg`、`recorded`、`simulator`。`proposed`、`confirmed`、`rejected`。確認はその `planRevision` と `contentHash` に対してだけ有効 |

内容ハッシュは `review` と viewport を含めません。ズームしても、人が確認したものや受領証の根拠は変わりません。

## 検査 {#validation}

各問題はコード、JSON パス、関係する要素を持ちます。エラーはスケッチを不正にし、警告はしません。

| コード | 意味 |
|---|---|
| `non_finite_number`、`invalid_json`、`unknown_field`、`missing_field` | NaN や Infinity、壊れた JSON、版にないフィールド、必須フィールドの欠落 |
| `unknown_primitive`、`unknown_relation` | この版が知らない種類。描かず、推測もしない |
| `inverted_box`、`degenerate_arrow`、`out_of_bounds`、`missing_frame` | 角の順序が逆、長さのない矢印、画像外の座標、軸の座標系がない回転の手がかり |
| `dangling_reference`、`reference_kind_mismatch`、`duplicate_id`、`duplicate_track` | 存在しないもの・違う種類への参照、ID や物体トラックの重複 |
| `point_outside_parent` | 矩形に `part-of` の点が矩形の外にある。その関係のない目標点はどこにあってもよい |
| `observation_mismatch`、`invalid_hash`、`space_source_mismatch`、`unit_mismatch`、`transform_mismatch` | 計画が別のフレームを指す、ハッシュが `sha256:` でない、空間が元に合わない、単位が空間のものでない、`imageToView` が手順から作られるものと違う |
| `unsupported_primitive`、`unsupported_relation`、`unsupported_intent` | プロファイル指定時、その方策が受け付けないもの |
| `stale_confirmation`、`track_unresolved`、`clock_unsynced`（警告） | 別の版への確認、解決していない物体トラック、同期していない時計 |

## オーバーレイと手での編集 {#overlay}

`render` は `overlay.svg`、`policy-raster.svg`（`--png` で PNG も）、`sketch.json`、`manifest.json` を書き出します。オーバーレイは各要素を正準座標のまま `imageToView` を変換に持つグループに置き、`data-sketch-id` と `data-sketch-kind` を付け、スケッチ全体を `<metadata id="docsvg-robot-sketch">` に入れます。背景は SHA-256 がスケッチの元と一致するときだけ埋め込みます。

`import` はオーバーレイを変換ごと読み戻します。SVG エディタで移動・拡大縮小・追加・削除した形は、メタデータにある版に対するパッチの `set-geometry`、`add`、`delete` 操作になります。二つの点の間の矢印は点に従い、点を消すとそれを参照するものも消えます。メタデータのない SVG には `--base` が必要です。

方策用の画像はオーバーレイとは別に、プロファイル自身の大きさ・色・線幅で描きます。マニフェストは描いたもの、描かなかったもの、描き方が方策の学習データと照合されていないことを示します。

## 座標 {#coordinates}

`project --to view|device|page` は各要素の正準座標と変換後の座標を並べ、使った行列とともに返します。ページ座標にはページ ID と画像が占める矩形（`--page-id`、`--page-rect`）が必要で、既定でページに置くことはありません。表示・デバイス・ページの座標をスケッチに書き戻すことはありません。

`resolve` はキャリブレーションを受け取り、各位置をその座標系で状態とともに返します。

| アダプタ | 解決に使うもの | 示すこと |
|---|---|---|
| `--planar` | 画像からメートル単位の平面へのホモグラフィ | 平面上の点は `resolved`。矩形は `ambiguous`（平面上の位置ではなく物体）。有効範囲外は `ambiguous` |
| `--pinhole` | 内部パラメータ、カメラから座標系への行列、同じ観測の深度サンプル | 近くにサンプルがなければ `missing-depth`。レンズ歪みは `unsupported` |
| `--spatial` | drawing-unit のスケッチ向けの [`docsvg spatial map`](spatial.md) の `spatial.json` | 図面のハッシュやキャリブレーションの版が違えば `stale-calibration` |

別のカメラ、画像サイズ、単位（`mm` は換算せず拒否）、座標系の向き、キャリブレーションの版はスケッチ全体を理由付きで拒否します。回転の手がかりは対応付けません。画像の軸はロボットの軸ではありません。`cartesianIntent` は常に `refused` です。スケッチは把持、経路、接触力、関節軌道を決めないからです。

## 方策 {#policies}

方策プロファイル（`docsvg sketch profile` がデモのものを出力）は、アダプタが受け付けて返すものを示します。要素と関係、画像の大きさと合わせ方、行動の次元と長さ、単位、正規化、身体、環境、鮮度の上限、描き方、コード・重み・ライセンスの出所です。デモのプロファイルは Action-Sketcher の LIBERO 設定の記述であり、実行していません。

| docsvg | Action-Sketcher の回答キー | 状態 |
|---|---|---|
| `box` | `bbox` | 記述どおり。実行では未確認 |
| `point` | `point` | 記述どおり。未確認 |
| `translation-arrow` | `arrow` | 記述どおり。未確認 |
| `rotation-cue`（x 軸、時計回り） | `rotation_x_cw` | 記述どおり。未確認。ほかの軸は非対応 |
| `path` | なし | 符号化しない |
| 関係、意図 | なし | 指示文はプロンプトの本文に入れる |

`decode` は記録された応答を `sketch-proposed`（新しい版、`model-proposed`、確認待ち）、`action-candidate`、`no-result`、`rejected` のいずれかにします。モードは応答の `isAction` で決まり、本文中のモードトークンは何も許可しません。推論の段階で一緒に返った行動配列（参照実装はそこでゼロを返す）は捨て、停止とはみなしません。別のセッション・要求・観測・計画の版への応答、別の画像サイズ、形・単位・正規化・身体・環境の違う行動、不完全または壊れた回答、未知のキーはコード付きで拒否します。

## 受領証と記録 {#replay}

検査は受領証を発行します。内容ハッシュ、観測、表示アセットの版、キャリブレーション、方策という根拠を記録します。後で確かめると `validated`、`superseded`（計画が改訂された）、`stale`（観測、カメラ、表示アセット、キャリブレーション、方策、セッションが変わった、または記録の時計で鮮度の上限を過ぎた）、`unresolved` のいずれかになります。viewport だけの変化では有効なままです。指令は冪等キーを持ちます。同じキーなら最初の結果を返し、同じキーで内容が違えば競合、取り消し後の結果は捨てます。取り消しはロボットが止まったことを意味しません。

記録は、スケッチ、検査、観測、キャリブレーション、パッチ、方策への要求、取り消し、記録された応答、解決、往復変換の列で、それぞれ期待される結果を持ちます。`replay` は記録の時計でそれらを確かめます。`metrics` は往復変換、オーバーレイと方策用画像の一致、再現性、記録で検出した競合、規模ごとの所要時間（このマシンでの計測）を測ります。どれもロボットの成功率ではありません。`document_svg::action_sketch::metrics::summarize_runs` は、手元にあればシミュレーションと実機、タスクとサブタスクの成功を分けて集計します。

## 注意点 {#pitfalls}

> [!WARNING]
> スケッチは行動ではありません。矩形・点・矢印は深度、把持、経路、力を決めず、ここのアダプタはどれもロボットへの指令に変えません。解決したスケッチは自分の計画器と安全層に渡してください。

> [!WARNING]
> Action-Sketcher への対応付けは公開された記述とコードに従っており、モデルの実行では確認していません。方策用画像の色と線幅は学習データと比べていません。比べたときだけ `verifiedAgainstTraining` を設定してください。

> [!WARNING]
> 画像の座標はロボットの座標ではありません。単位は換算せず、画像中の回転の手がかりをロボットの軸とはみなしません。キャリブレーションを渡し、各位置の状態を読んでください。

> [!WARNING]
> ファイル名や撮影時刻が同じ二つのフレームは別の観測です。元は SHA-256 で、観測は ID で特定し、別の観測に対して作られた応答やパッチは拒否します。

## 関連ページ {#related}

- [平面図からロボットの地図へ](spatial.md): `resolve --spatial` が読むキャリブレーション。
- [ロボット作業カード](work-cards.md): 各手順が文書中の根拠に基づく作業。
- [実演から作業カードの下書きを作る](demonstrations.md): 人がやって見せた録画から、カードとスケッチの下書きを作る。
- [AI プロンプト向けの SVG](ai.md): MCP サーバーの読み取り専用ツール `validate_action_sketch`。
- [機能の一覧](capabilities.md): 各ランタイムでの `action_sketch` 操作。
