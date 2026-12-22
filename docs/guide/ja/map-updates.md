# 巡回の記録から地図の更新案を作る

`docsvg robotlog deviations` はロボットの周囲と平面図の違いを見つけ、`docsvg spatial update` は人が承認した違いから新しい Nav2 地図の案を作ります。変わるセルは、すべて根拠と結び付けて一覧にします。

平面図は古くなります。通路にパレットが置かれ、扉が閉まったままになり、柱が撤去されます。カメラの記録と図面を見比べたモデルは、何がいつ違っていたかを答えられます。どこかは尋ねません。場所は記録された位置とレーザーから決め、レーザーで確かめられないものには場所を付けません。ロボットには何も送りません。できるのは、今の地図とは別のフォルダーに入ったファイルです。

## 始める前に {#before}

- [位置付きで読める記録](robotlog.md)。`LaserScan` のトピックが入っていることと、カメラの水平画角がわかっていることが必要です。
- [`docsvg spatial map`](spatial.md) が書いたフォルダーと、その元になった図面と指定ファイル。ロボットは同じ地図の上で自己位置を推定している必要があります。

## 違いを見つける {#deviations}

```bash
docsvg robotlog schema --deviations > deviations.schema.json
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 0 --end 6 --fps 1 --output reads/1
docsvg robotlog deviations run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 60 --deviations deviations.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output changes.json
```

モデルには `reads/1` のフレーム、図面、スキーマを渡します。`deviations.json` の違いは、何が、いつ、どのくらい続きそうか、フレームのどこからどこまでかを示します。

```json
{"id": "pallet", "kind": "obstacle", "persistence": "temporary",
 "start_seconds": 0.8, "end_seconds": 1.2, "frame_seconds": 1.0,
 "text": "A pallet stands in the aisle.",
 "image_left": 0.32, "image_right": 0.68, "confidence": null}
```

```text
located pallet (obstacle): 45 laser return(s) 2.00925 m from the camera
unlocated shelf (not_confirmed): no laser ray passes through an obstacle of the drawing there; walls are not taken off
1 located, 1 not. A person accepts or rejects each; docsvg spatial update makes a map proposal from the accepted ones.
```

| `kind` | レーザーで確かめられる条件 |
|---|---|
| `obstacle` | その方向の反射が 3 点以上、地図で空いている床の上にまとまっていて、占有セルから 0.15 m より離れている。範囲は、それらを囲む最小の長方形を各辺 0.1 m 広げたもの |
| `closed_door` | 反射が 3 点以上、図面の `opening` の中にある。範囲はその開口部 |
| `missing` | 3 本以上の光線が図面の `obstacle` を通り抜けて奥に届き、そこからの反射はそれより少ない。範囲はその障害物 |

場所が決まったものは、範囲の付いた[注釈](annotations.md)として人の確認を待ちます。残りは場所未確定（`unlocated`）として、文章と理由を添えて一覧にします。`changes.json` には入らないので地図に届くことはなく、終了ステータスは 1 になります。`not_confirmed` 以外の理由は[所見](robotlog.md#findings)と同じです。

## 承認するか却下する {#review}

```bash
docsvg manifest floor.svg --output anchors/floor
docsvg session open --manifest anchors/floor/manifest.json --session-id s-1 --level review \
  --annotations changes.json --output s-1.json
docsvg session replay s-1.json decisions.json --manifest anchors/floor/manifest.json --output s-1.json
```

`decisions.json` には、[セッション](sessions.md#open)の `approve` と `reject` のコマンドを、決めた人とともに書きます。承認の前に範囲を直すこともできます。たとえばパレット全体に広げると、地図には確認後の図面上の範囲を使います。

## 地図の案を作る {#update}

```bash
docsvg spatial update maps/floor1 --drawing floor.svg --spec floor.spec.json \
  --annotations s-1.json --expires 2026-12-24T18:00:00+09:00 --permanent door \
  --output maps/floor1-proposal
```

```text
pallet: pallet temporary keepout: 112 cell(s) open -> keepout
door: door-1 taken off the drawing: 64 cell(s) free -> occupied
column: column-1 taken off the drawing: 88 cell(s) occupied -> free
note: a proposal: the present map is as it was, and nothing was sent to a robot
note: a keepout does not end by itself: Nav2 knows no expiry. Build again with docsvg spatial map --as-of when it has passed
proposed: 264 cell(s) differ, 9 region(s) as before, in maps/floor1-proposal
```

| 承認した内容 | 変わるもの |
|---|---|
| `temporary` の障害物、閉じた扉 | 指定ファイルの進入禁止ゾーン（`temporary_keepouts`）。期限は `--expires`。図面はそのまま |
| `permanent` の障害物 | `</svg>` の前に `<polygon id="as-built-…">` を加え、障害物の規則を足す |
| `permanent` の閉じた扉 | 図面から開口部を外す。その部分の壁が閉じる |
| `permanent` のなくなった障害物 | 図面からその障害物を外す |
| `temporary` のなくなった障害物 | 何も変えず、地図に残す |

`--temporary ID` と `--permanent ID` を指定すると、モデルの答えより優先します。`unclear` のものは、指定するまで使いません。図面ファイルのほかの部分は 1 バイトも変わりません。グループの要素、自分の ID がない要素、ほかから参照されている要素は外さず、DXF も編集しません。その場合は `applied: false` とし、理由を `by_hand` に書きます。新しい地図には入らず、終了ステータスは 1 です。

## 案を読む {#proposal}

| ファイル | 内容 |
|---|---|
| `update.json` | 変更ごとの根拠とセル、使わなかった注釈とその理由 |
| `spec.json`、`floor.revised.svg` | 新しい地図の指定ファイルと、変わった場合はその図面 |
| `map/` | 新しい地図。`docsvg spatial map` と同じく作成し、読み戻したもの |

変更には、根拠にした記録の SHA-256 と秒、動画のフレーム、レーザーのスキャンが付きます。セルは、新しい画像の上から数えた `[行, 最初の列, 最後の列]` です。

```json
{"layer": "keepout_mask", "from": "open", "to": "keepout", "cells": 112,
 "runs": [[194, 119, 119], [195, 117, 120], …]}
```

承認した違いで説明できないセルが変わるとき、ほかの領域が変わるとき、加えた要素が承認した場所にないとき、図面・指定ファイル・注釈がその地図のものでないときは案を断り、フォルダーには何も残しません。スキーマは `schemas/spatial-1.0.schema.json` です。

## 進入禁止の期限が過ぎたら {#expiry}

```bash
docsvg spatial map maps/floor1-proposal/floor.revised.svg --spec maps/floor1-proposal/spec.json \
  --as-of 2026-12-25T00:00:00+09:00 --output maps/floor1-next
```

`--as-of` を付けると、その時刻までに終わった一時的な進入禁止を除きます。付けなければすべて地図に入るので、同じファイルからはいつも同じ地図ができます。

## Rust から使う {#api}

```rust
use document_svg::spatial::update::{UpdateOptions, propose};

let options = UpdateOptions { expires: Some("2026-12-24T18:00:00+09:00".into()), ..Default::default() };
let update = propose(map, drawing, &spec, &document, &notes, &options, output)?;
for change in &update.changes {
    println!("{}: {:?}", change.annotation, change.changed);
}
```

`robotlog::locate_deviations` は `docsvg robotlog deviations` と同じことをします。どちらも MCP のツールはありません。

## 確かめていないこと {#unverified}

合成した巡回の記録と、作り物の答えで確かめました。ロボット、ROS、モデルは使っていません。次のことは確かめていません。

- モデルが記録だけから一時的か恒久的かを見分けられるか、フレームの中で物の端をどれだけ正しく示せるか。
- 長い巡回をモデルに見せる費用。
- 実際のレーザーと自己位置推定。許容差の 0.15 m は決めた値で、測った値ではありません。
- 動いている Nav2 での新しい地図の読み込み。

## 落とし穴 {#pitfalls}

> [!WARNING]
> **レーザーに見えるのは手前の面だけです。** 障害物の範囲はスキャンが当たった部分で、奥行きは含みません。承認する前に、物全体まで広げてください。

> [!WARNING]
> **Nav2 は期限を知りません。** 進入禁止は、それを除いた地図を読み込むまで残ります。期限が過ぎたら作り直してください。

> [!WARNING]
> **位置のずれは新しい壁に見えます。** 自己位置が 0.15 m より大きくずれたロボットには、どこにでも障害物があるように見えます。同じ時刻に壁沿いの違いがいくつも出たら、疑うべきは床ではなく自己位置です。

> [!WARNING]
> **床を空ける変更のほうが危険です。** なくなった障害物を外すと、ロボットがそこを走れるようになります。レーザーが確かめたのは一つの高さだけなので、現地で確認してください。

## 関連ページ {#related}

- [ロボットの記録を平面図に置く](robotlog.md): 記録の読み取りと、所見の配置。
- [平面図からロボットの地図へ](spatial.md): 指定ファイル、地図、その検査。
- [注釈セッション](sessions.md): 誰が何を承認したか。
- [コマンドライン](cli.md): `docsvg` のすべてのコマンド。
