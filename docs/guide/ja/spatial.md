# 平面図からロボットの地図へ

`docsvg spatial` は校正した SVG や DXF の平面図から、Nav2 の占有格子地図、進入禁止（keepout）フィルタのマスク、ゾーンのファイルを map 座標系のメートル単位で作り、書き出したファイルをすべて読み戻して、各セルがどの図面要素から来たかをたどれるようにします。

壁、開口部、床、障害物、進入禁止領域、不明領域、作業セル、ドック、経由点は、要素の ID、SVG のグループ、DXF のレイヤーで指定します。色では決めません。図面がメートルになるのは、指定した校正を通したときだけです。残差つきで当てはめる基準点か、図面が宣言する単位と明記した縮尺のどちらかです。ここでは ROS、Nav2、ロボットを一切動かしません。ファイルは Nav2 の map_server の形式に従いますが、読み込み、経路計画、走行はロボット側の環境で行います。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を見てください。
- 壁、開口部、ゾーンがそれぞれ ID をもつ別の要素で、名前のある SVG グループや DXF レイヤーに入っている SVG または DXF の平面図。領域は閉じた輪郭にします。壁は厚さを指定すれば線でもかまいません。形として使う文字は先にパスに変換してください。
- 図面上の座標と地図上の座標（メートル）がわかっている 2 点以上。たとえば現地で測った建物の角です。または、単位（SVG の `width` が `mm`、`cm`、`in`、DXF の `$INSUNITS`）と縮尺（1:50、1:1 など）を宣言している図面。

## 地図を作る {#quick}

```bash
# 1:50 の平面図から地図、進入禁止マスク、ゾーン、マニフェストを作る
docsvg spatial map floor.svg --spec floor.spec.json --output maps/floor1

# フォルダーを読み戻し、すべてのファイルをマニフェストと比べる
docsvg spatial verify maps/floor1

# 地図上の点 (3.2, 1.5) がどのセルにあり、どの図面要素がそのセルを決めたか
docsvg spatial locate maps/floor1 --point 3.2,1.5

# プランナーの経路を、現在の校正のものなら図面に描き戻す
docsvg spatial overlay maps/floor1 --path plan.json --drawing floor.svg --output plan.svg
```

`map` は校正、地図、すべての指摘を表示します。

```text
Source: floor-mm.svg (SVG), sha256 2f72f5fe…
Calibration floor1-2026-12: measured, 0.0500000000027 m per drawing unit, largest residual 0.000000566 m
Map: 309 x 280 cells at 0.05 m, origin (-2.55, -3.55) in frame map: 32626 free, 4636 occupied, 49258 unknown; 1296 keepout cells
Regions: 1 dock, 1 free, 1 keepout, 1 obstacle, 2 opening, 1 unknown, 2 wall, 1 waypoint, 1 work_cell; 1 drawn element(s) not selected by any rule
Wrote map.pgm (nav2-map-image)
Wrote map.yaml (nav2-map-yaml)
Wrote keepout_mask.pgm (nav2-keepout-mask-image)
Wrote keepout_mask.yaml (nav2-keepout-mask-yaml)
Wrote zones.json (zones)
Read back: 54 of 54 comparisons passed
Status: ok (not loaded in ROS or Nav2)
```

終了ステータスは、地図を書き出して意図どおりに読み戻せたときに 0、作らなかったときや読み戻しが合わなかったときに 1 です。どちらの場合も理由は `spatial.json` にあります。`--json` はマニフェスト全体を出力します。AI エージェントからは `docsvg mcp` の `spatial_map` ツールで、Rust からは `document_svg::spatial` で同じことができます。

```rust
use std::path::Path;
use document_svg::spatial::{build, load_spec, verify, Status};

let spec = load_spec(Path::new("floor.spec.json"))?;
let manifest = build(Path::new("floor.svg"), &spec, Path::new("maps/floor1"))?;
assert_eq!(manifest.status, Status::Ok, "{:?}", manifest.reasons);
assert!(verify(Path::new("maps/floor1"))?.passed);
```

## 指定ファイル {#spec}

指定ファイルは JSON です（`schema: document-svg/spatial-spec`、スキーマは `schemas/spatial-1.0.schema.json`。`docsvg spatial schema` で表示できます）。

```json
{
  "schema": "document-svg/spatial-spec",
  "schema_version": "1.0",
  "frame_id": "map",
  "calibration": {
    "revision": "floor1-2026-12",
    "source_sha256": "2f72f5fe9a947525b92782a81d2c25e69d503cd670665070847e54d492acc918",
    "method": "control_points",
    "model": "similarity",
    "drawing_unit": "mm",
    "drawing_scale": 50,
    "max_residual_m": 0.01,
    "control_points": [
      {"id": "A", "drawing": [10, 170], "map": [2.0, -3.0]},
      {"id": "B", "drawing": [250, 170], "map": [12.392305, 3.0]},
      {"id": "C", "drawing": [250, 10], "map": [8.392305, 9.928203]},
      {"id": "D", "drawing": [10, 10], "map": [-2.0, 3.928203]}
    ]
  },
  "rules": [
    {"class": "free", "groups": ["floor"]},
    {"class": "wall", "ids": ["wall-outer"]},
    {"class": "wall", "ids": ["wall-inner"], "thickness_m": 0.1},
    {"class": "opening", "groups": ["openings"]},
    {"class": "obstacle", "id_prefixes": ["column-"]},
    {"class": "keepout", "id_prefixes": ["keepout-"]},
    {"class": "unknown", "ids": ["storage"]},
    {"class": "work_cell", "ids": ["cell-A"], "properties": {"height_m": 0.9}},
    {"class": "dock", "ids": ["dock-1"], "yaw_deg": 120},
    {"class": "waypoint", "id_prefixes": ["wp-"]}
  ],
  "map": {"resolution": 0.05, "padding_m": 0.5},
  "robot": {"name": "my-amr", "footprint_radius_m": 0.25}
}
```

ルールは `ids`、`id_prefixes`、`groups`（要素を囲む SVG グループの ID）、`layers`（DXF）で要素を選びます。ルールは順に試し、最初に当てはまったものが決めます。複数に当てはまる要素は `rule-overlap`、何にも当てはまらないルールは `rule-unmatched` として報告します。どのルールにも選ばれなかった要素は `unassigned` に並べ、地図には入れません。

| `class` | 描き方 | 地図上 |
|---|---|---|
| `free` | 閉じた輪郭 | 通れる床 |
| `unknown` | 閉じた輪郭 | 不明（未測量、立ち入れない） |
| `wall` | 閉じた輪郭、または `thickness_m` つきの中心線 | 占有 |
| `opening` | 壁をまたぐ閉じた輪郭（扉） | 完全に覆う壁のセルを空ける |
| `obstacle` | 閉じた輪郭、または `thickness_m` つきの中心線 | 占有。開口部でも空けない |
| `keepout` | 閉じた輪郭 | 地図には入れず、進入禁止マスクへ |
| `work_cell` | 閉じた輪郭 | 地図には入れず、`properties` とともに `zones.json` へ |
| `dock`、`waypoint` | 任意の輪郭（その中心）、または線（始点と、線に沿った向き） | 地図には入れず、`zones.json` の姿勢へ |

`map` では解像度（1 セルあたりのメートル、既定 0.05）、領域のまわりの余白（既定 0.5 m）、どの領域にも入らない場所の扱い（`outside`：`unknown` または `free`）、map_server のしきい値（既定は `occupied_thresh` 0.65、`free_thresh` 0.196）、`negate` を決めます。`origin` と `size_m` を指定すると、地図の範囲をそれに固定します。

`temporary_keepouts` は、図面にない進入禁止ゾーンを加えます。それぞれに `id`、地図座標（メートル）の `polygon`、終わる時刻 `expires` を書きます。その時刻を過ぎてから `--as-of TIME` を付けて作り直すまで、マスクと `zones.json` に入ります。[地図の更新案](map-updates.md)が書き込む欄です。

## 校正と単位 {#calibration}

図面座標は、SVG のすべての変形を適用したあとのユーザー単位（ルートの `viewBox` の単位、y は下向き）、または DXF の図面単位（y は上向き）です。地図座標は ROS REP 103 の座標系のメートルで、x が前、y が左、z が上です。既定でメートルとみなすものはありません。px、pt、単位なしの長さで描いた SVG には物理的な大きさがないので、基準点を通してだけ測ります。

| `method` | 必要なもの | 結果 |
|---|---|---|
| `control_points`、`model: similarity`（既定） | 2 点以上 | 回転、ひとつの縮尺、平行移動。SVG の下向きの y は上向きにします。3 点以上なら残差で当てはまりを測ります（`measured`）。ちょうど 2 点だと当てはまりが厳密になり、`calibration-unverified` の警告が出ます |
| `control_points`、`model: affine` | 一直線上にない 3 点以上 | 伸びたスキャン向けに x と y の縮尺、せん断を別々に求めます。4 点以上で残差が出ます |
| `declared` | 単位を宣言している図面、`drawing_scale`（1:N の N）、`anchor`（図面上の 1 点とその地図上の位置）、`rotation_deg` | 何も測らないので、`calibration-unverified` の警告が出ます |

`spatial.json` には、方式、両向きの変換（`frame.drawing_to_map`、`frame.map_to_drawing`：x' = a x + c y + e、y' = b x + d y + f）、図面単位あたりのメートル、回転、基準点ごとの当てはめ位置と残差、RMS と最大の残差、図面が単位を宣言していればそこから決まる縮尺を記録します。

## 領域がセルになるまで {#raster}

地図は map 座標系の格子で、yaw は 0、原点は解像度の格子にそろえます。セル `[col, row]` は `map.pgm` の左からの列と上からの行です。中心は x = origin_x + (col + 0.5) × resolution、y = origin_y + (height − row − 0.5) × resolution で、画像のいちばん上の行が y のいちばん大きいところです。セルに印をつける規則はふたつです。

- **接触**（壁、障害物、進入禁止領域、不明領域）：領域が少しでも重なるセルすべて。1 セルより薄い壁もセルをふさぎ、進入禁止領域が描いたより小さくなることはありません。
- **中心**（床と開口部）：中心が領域の内側にあるセル。領域の輪郭は偶奇規則で組み合わせるので、内側の輪郭は穴になります。

後のものが優先します。外側、床、不明、開口部、壁（そのセルの壁を開口部がすべて覆う場合を除く）、障害物の順です。扉の枠のように扉が一部しか覆わない壁のセルは占有のままです。扉は壁の厚さ全体をまたぎ、両側の面から少しはみ出すように描いてください。

| 状態 | 画素値（`negate: 0`） | map_server の読み取り |
|---|---|---|
| 空き | 254 | 0 |
| 占有 | 0 | 100 |
| 不明 | 205 | -1 |

進入禁止領域は同じ格子の `keepout_mask.pgm` に入ります。内側が 0（100、進入禁止として読まれる）、それ以外が 254（0 として読まれる）です。しきい値を変えると、map_server がそれぞれを意図どおりに読み戻す別の灰色を選びます。値は `raster.values` に記録します。

読み戻しは、Nav2 Jazzy の map_server（`nav2_map_server/src/map_io.cpp` の `loadMapFromFile`）の三値規則に従います。画素 v を浮動小数点の v / 255 にし（`negate: 1` でなければ 1 − v / 255）、`occupied_thresh` 以上なら占有、`free_thresh` 以下なら空き、その間は不明です。比較は単精度の float で行います。そのため、しきい値にちょうど重なる灰色はそのしきい値の側に読まれます。`negate: 1`、`free_thresh` 0.2 では 51 が空きです。Humble など以前の版のソースは倍精度で厳密な比較（`occupied_thresh` より大きければ占有、`free_thresh` より小さければ空き）をしており、そこでは 51 は不明です。書き出す灰色は、Jazzy の float の規則と Humble の倍精度の厳密な規則のどちらでも同じ状態に読まれるものを選ぶので、不明は両方で不明と読まれる 52 で書きます。両方の規則で 3 状態のどれかとして読まれる 8 ビットの灰色がないしきい値（たとえば `negate: 1`、`free_thresh` 0.2、`occupied_thresh` 0.2000001、あるいは Humble が何も空きと読まない `free_thresh` 0）は、読まれない状態を示して `out-of-range` で拒否し、何も書き出しません。既定のしきい値ではしきい値に重なる灰色がないので、出力は変わりません。この契約は Jazzy と Humble のソースから書いたもので、map_server を動かして確かめてはいません。

Jazzy の規則は、ソースだけでなく実際のプログラムとも照合しています。`scripts/record-nav2-jazzy-map-server.py` は、動いている Jazzy の `map_server` に、0〜255 のすべての灰色を並べた PGM を 534 通りのしきい値（`negate` の両方、既定値、上の境界の例、両方のしきい値を k/255 に置いた場合）で `load_map` サービスから読み込ませます。各画素がどの状態になったかは、コンテナイメージのダイジェストとパッケージの版（`ros-jazzy-nav2-map-server` 1.3.14）と一緒に `tests/fixtures/spatial/nav2-jazzy-map-server.record.txt` に記録してあります。ユニットテストは読み戻しの規則と `docsvg spatial map` が書く灰色をこの記録と突き合わせ、ワークフロー `Nav2 map_server record` は読み込みをやり直して記録と比べます。この記録が確かめているのは map_server による画像の読み込みだけです。Costmap2D、プランナー、シミュレーション、実機は含みません。Humble の規則は引き続きソースから書いたものです。

## ファイルと読み戻し {#outputs}

| ファイル | 内容 |
|---|---|
| `map.pgm`、`map.yaml` | nav2_map_server 用の占有格子地図。8 ビットのバイナリ PGM と、その YAML（`image`、`mode: trinary`、`resolution`、`origin [x, y, 0.0]`、`negate`、`occupied_thresh`、`free_thresh`） |
| `keepout_mask.pgm`、`keepout_mask.yaml` | Nav2 の進入禁止フィルタのマスク。進入禁止領域があるときだけ |
| `zones.json` | ゾーン、作業セル、ドック、経由点を map 座標系のメートルで。それぞれ要素の ID、グループ、レイヤーつき |
| `spatial.json` | マニフェスト。図面とその SHA-256、版、座標系、校正、ラスター化の規則、図面座標の形をもつ領域、指摘、ファイル、読み戻し。スキーマは `schemas/spatial-1.0.schema.json` |

同じ図面と指定ファイルからは同じバイト列を書き出します。地図はどれも、書き出し側とコードを共有しない PGM と YAML の読み取り側で読み戻して比べます。ファイルのハッシュ、YAML の各項目、画像の大きさ、map_server 自身の三値規則で数えた空き・占有・不明のセル数、進入禁止のセル数、そして領域ごとに内側の奥にある確認用セル 1 つです。確認用セルは YAML の原点と解像度から探し、状態が領域のものと同じで、その中心を逆変換で戻した点が領域の図面要素の中にあることを確かめます。`docsvg spatial verify` は同じ比較をあとから行い、`locate` はセル、その状態、印をつけた要素を返します。

`revision` がすべてを結びつけます。図面の SHA-256、指定ファイルの SHA-256、校正の版、ルールと描いた領域から求めた形状の版です。`zones.json` にも同じものが入ります。

## Nav2 での読み込み {#nav2}

以下はファイルの使い方として想定している手順です。docsvg のテストでは実行していないので、お使いの Nav2 の版で確かめてください。YAML は ROS 2 Humble と Jazzy の nav2_map_server の形式に従います。

```yaml
map_server:
  ros__parameters:
    yaml_filename: "maps/floor1/map.yaml"
filter_mask_server:
  ros__parameters:
    frame_id: "map"
    topic_name: "/keepout_filter_mask"
    yaml_filename: "maps/floor1/keepout_mask.yaml"
costmap_filter_info_server:
  ros__parameters:
    type: 0
    filter_info_topic: "/costmap_filter_info"
    mask_topic: "/keepout_filter_mask"
    base: 0.0
    multiplier: 1.0
global_costmap:
  global_costmap:
    ros__parameters:
      filters: ["keepout_filter"]
      keepout_filter:
        plugin: "nav2_costmap_2d::KeepoutFilter"
        enabled: true
        filter_info_topic: "/costmap_filter_info"
```

上の `type`、`base`、`multiplier` は `spatial.json` の `nav2.keepout.filter_info` にあります。`zones.json` のドックと経由点は `map` 座標系の姿勢（x と y はメートル、yaw はラジアン）なので、目標や充電ドックの設定に使えます。

ここで確かめていないこと：起動した map_server やコストマップフィルタでの読み込み、シミュレーションや実機のロボットでの経路計画と走行、経路に沿ってロボットが扉や通路を通れるかどうか。機体の形の確認は静的なものだけです。`robot.footprint_radius_m` か `robot.footprint` を指定すると、ドックと経由点ごとに、その姿勢で機体の下のセルがすべて空きで進入禁止領域の外かどうかを示します（`footprint_clear`）。

## 経路を図面に戻す {#overlay}

プランナーの結果は、map 座標系の JSON で受け取ります。

```json
{
  "schema": "document-svg/spatial-path",
  "frame_id": "map",
  "calibration_revision": "floor1-2026-12",
  "status": "succeeded",
  "planner": "nav2 NavFn, my config",
  "poses": [[2.549, -0.951], [3.848, -0.201], [4.763, 3.214]]
}
```

`docsvg spatial overlay` は経路を元の SVG（`--drawing`。地図を作ったときと同じファイルでなければなりません）か、マニフェストから描いた領域の上に描き、通った占有・不明・進入禁止のセルを報告します。次の場合は何も描きません。

| コード | 理由 |
|---|---|
| `planning-failed` | `status` が `succeeded` 以外。失敗は失敗として報告し、空の経路にはしません |
| `empty-path` | 成功なのに姿勢が 2 つ未満 |
| `status-missing` | 経路計画が成功したかどうかを示していない |
| `frame-mismatch` | 別の座標系か、座標系の指定がない |
| `revision-missing`、`revision-mismatch` | 校正の版がない、違う、または `geometry_revision` が違う。この図面に対しては古い経路です |
| `map-changed`、`drawing-changed` | 地図のファイルか図面が、マニフェストに記録したものと違う |

姿勢は `{"x": …, "y": …}` や、`nav_msgs/Path` と同じ `{"pose": {"position": {"x": …, "y": …}}}` でもかまいません。座標系は `header.frame_id` でも指定できます。

## 確かめること {#checks}

次の場合は `spatial.json` 以外は何も書き出さず、理由を並べます。

| コード | 意味 |
|---|---|
| `calibration-missing` | 校正がない |
| `calibration-insufficient` | 基準点が足りない、重なる、一直線上にある、または基準位置がない |
| `calibration-residual` | 当てはめからの基準点のずれが `max_residual_m`（既定 0.02 m）を超える |
| `calibration-stale` | `source_sha256` がこの図面のものでない |
| `calibration-mirrored` | 当てはめが図面を鏡像にする |
| `scale-unknown` | 単位のない図面（px、pt、単位なし）や `drawing_scale` のない指定で `declared` を使った |
| `unit-mismatch` | `map_unit` が `m` でない。図面が `drawing_unit` と違う単位を宣言している、または宣言していない。当てはめが `drawing_scale` と 1 % 以上ずれる |
| `out-of-range`、`map-too-large` | 解像度、しきい値、厚さ、機体の形が範囲外。セルが 67,108,864 を超える |
| `open-region`、`thickness-required`、`degenerate-region` | 閉じていない領域。`thickness_m` のない開いた壁や障害物。面積のない輪郭 |
| `unsupported-geometry` | ルールが選んだが読めない要素（DXF のスプライン、ブロック、SOLID 塗り、SVG の画像） |
| `rule-invalid`、`spec-invalid`、`nothing-to-map` | 何も選ばないルールや項目の誤用、矛盾する指定、何も選ばれていない |
| `temporary-keepout` | 一時的な進入禁止に、固有の ID、面積、読める `expires` のどれかがない |

警告（`calibration-unverified`、`source_sha256` がないときの `calibration-unbound`、`control-point-outside-drawing`、`implausible-size`、`opening-not-convex`、`region-outside-map`、`pose-blocked`、`footprint-blocked`、`rule-overlap`、`rule-unmatched`）では地図の作成は止まりません。文字と、どのルールにも選ばれなかった要素は「使っていないもの」として並べます。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **床の絵は、校正した床ではありません。** px と pt は画面や紙の単位です。基準点か、宣言された単位と縮尺がなければ何も書き出しません。印刷された縮尺バーを信じるより、現地で 2、3 点を測ってください。

> [!WARNING]
> **意味は ID とレイヤーからだけ決まります。** 灰色の塗りは壁ではなく、赤い塗りも進入禁止領域ではありません。ルールで指定してはじめてそうなります。実行のたびに `unassigned` と `rule-unmatched` を確かめてください。

> [!WARNING]
> **ドックの下のセルが空きでも、たどり着けるとは限りません。** 機体の形の確認は、その姿勢での静的なものだけです。ロボットがそこまで行けるか、どの扉を通るかは、プランナーと実際の走行で確かめることで、docsvg は行いません。

> [!WARNING]
> **ROS では読み込んでいません。** ファイルは map_server の形式に従い、その規則で読み戻していますが、map_server もコストマップもプランナーも起動していません。実機の前にシミュレーションで試してください。

## 関連ページ {#related}

- [巡回の記録から地図の更新案を作る](map-updates.md): レーザーで確かめた違いと、新しい地図の案。
- [製作](fabrication.md): 同じ SVG と DXF の読み取りで、実寸の輪郭から板を作る。
- [CAD、PCB、3D](cad.md): DXF、DWG などの CAD ファイルを SVG で見る。
- [AI プロンプト向けの SVG](ai.md#assistants): `spatial_map` を含む `docsvg mcp` のツール。
- [コマンドライン](cli.md): `docsvg` のすべてのコマンド。
- [ロボットの記録を平面図に置く](robotlog.md): ロボットのカメラの記録を位置付きで読み、所見をこの地図で図面に置く。
