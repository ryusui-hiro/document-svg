# ロボットの記録を平面図に置く

`docsvg robotlog` は、ROS 2 の記録（MCAP）を ROS なしで読みます。ロボットのカメラを、区間を選んで見るモデルのための動画として返し、各フレームにロボットの位置を付け、モデルの所見を平面図の注釈にします。

巡回点検のあと、モデルにカメラの記録を見せれば、いつ何が映っていたかを答えられます。それがどこだったかも、ロボットの自己位置として同じ記録に入っています。docsvg はこの二つを結び付けます。モデルが答えるのは時刻だけで、場所は記録された位置と[校正した平面図](spatial.md)から決めます。モデルに座標は尋ねません。記録は読むだけです。どこにも送らず、ROS のノードも動かさず、ロボットに命令も出しません。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を見てください。
- MCAP の記録。`ros2 bag record -s mcap` が書き出す形です。SQLite の記録（`.db3`）は先に `ros2 bag convert` で変換し、ファイル全体を圧縮したもの（`.mcap.zstd`）は先に展開してください。
- 所見を図面に置くには、`docsvg spatial map` がそのフロアについて書いたフォルダー、元の図面、そして同じ地図の上で自己位置を推定した記録。

## 記録を読む {#quick}

```bash
docsvg robotlog topics run.mcap
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --metadata
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 1.5 --end 5 --fps 1 --output reads/1
```

`topics` は、記録にあるトピックと、それぞれを何として読めるかを一覧にします。`--metadata` は、動画の長さ・大きさ・fps、位置のあるフレームの割合、モデルに渡す `video_id` を返します。最後のコマンドは、1.5 秒以上 5 秒未満のフレームを 1 秒に 1 枚書き出します。

```text
frame 1 at 1.400 s (-0.100 s from 1.500 s): at (2.472, -0.418) m, 30.0° in map
frame 2 at 2.400 s (-0.100 s from 2.500 s): at (2.905, -0.168) m, 30.0° in map
frame 3 at 4.600 s (+0.100 s from 4.500 s): at (3.858, 0.382) m, 30.0° in map, interpolated
no frame for 3.500 s: no frame was recorded within 0.5 s; the nearest is at 2.8 s
3 frame(s) into reads/1
```

`reads/1` には、フレームごとの PNG と `read.json` が入ります。フレームのない秒があれば、終了ステータスは 1 です。同じ要求を、`video_read_call` と同じ JSON でも渡せます（`--request request.json`）。項目は [SVG のモーションを動画としてモデルに見せる](video-read.md#read)と同じです。

## 読めるもの {#types}

| メッセージの型 | 使い道 |
|---|---|
| `sensor_msgs/msg/CompressedImage`（JPEG、PNG） | `--camera` |
| `sensor_msgs/msg/Image`（`rgb8`、`bgr8`、`mono8`） | `--camera` |
| `geometry_msgs/msg/PoseWithCovarianceStamped` | `--pose` |
| `tf2_msgs/msg/TFMessage` | `--pose /tf`。`/tf_static` は常に読む |
| `sensor_msgs/msg/LaserScan` | 所見のための `--laser` |

ほかの型、深度画像を含むほかの形式の画像、メッセージの定義がファイルにないトピック、CDR 以外の符号化は、理由を示して断ります。チャンクは無圧縮、LZ4、Zstandard を読み、チェックサムも確かめます。電源断などで途中で切れた記録は、最後の完全なレコードまで読み、その旨を注記します。

## フレームは作らない {#frames}

- **記録された中で最も近いフレーム。** 秒は、カメラの最初のメッセージから数えます。求めた秒ごとに最も近いメッセージを返し、どれだけずれているかを必ず `offset_seconds` に書きます。`--max-frame-offset`（0.5 秒）より離れていれば、理由とともに `missing` に載せます。どの秒にもフレームがなければ、読み取りを断ります。
- **同じフレームは 1 回だけ。** カメラの記録より高い fps を求めると、各フレームを 1 回ずつ返し、注記します。
- **画素単位。** `--crop` はカメラの画素で指定し、整数の画素まで広げます。`--size` は、画像を引き伸ばさずに中に収めます。上限は [`docsvg motion read`](video-read.md#limits) と同じです。

## 時刻と位置 {#time}

- **どの時計か。** メッセージには、センサーが付けた時刻（stamp）と、記録側が書き留めた時刻があります。読むトピックのすべてに stamp があり、記録側の時計との差が 2 秒以内なら stamp を使います。そうでなければ、すべてのトピックで記録側の時計を使い、注記します。`--metadata` はトピックごとの差を示します。`--time stamp` か `--time log` で自分で決めることもできます。どちらを使ったかは `video_id` に含まれます。
- **位置。** 間隔が `--max-pose-gap`（1 秒）以内の二つのサンプルの間は補間し、`interpolated` と示します。それより空いているときは、間隔の上限の半分以内にある最も近いサンプルを使います。それもなければ位置は付けず、`pose_missing` に理由を書きます。
- **共分散**は、最も近いサンプルのものです（xx、xy、yy は m²、yaw は rad²）。`/tf` のように記録にないときは `null` です。
- **座標変換。** `--pose /tf` では、`--map-frame`（`map`）から `--base-frame`（`base_link`）までの変換をつないで位置を求めます。

## 所見を平面図に置く {#findings}

モデルには、`docsvg robotlog schema` が出力する形（`schemas/robotlog-findings-1.0.schema.json`。Structured Outputs の strict モードで使えます）で所見を返させます。モデルが答えるのは、いちばんよく映っているフレームで、場所ではありません。

```json
{"schema": "document-svg/robotlog-findings", "schema_version": "1.0",
 "video_id": "docsvg-robot-cfb903584386f2703c6684bf", "revision": "cfb9…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "pallet", "start_seconds": 2.2, "end_seconds": 2.8, "frame_seconds": 2.4,
   "text": "A pallet stands in the aisle.", "label": "obstacle", "image_x": null, "confidence": null}]}
```

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --findings findings.json --read reads/1 --map maps/floor1 --drawing floor.svg --output notes.json
```

```text
placed pallet at map point [2.905256,-0.167949] (from the robot)
1 placed, 0 not. Every annotation needs a person's review.
```

`notes.json` は、図面に付けた[注釈](annotations.md)のサイドカーです。注釈は点で、`origin.type` は `ai`、レビューは `needs_review` です。根拠として記録とフレームの SHA-256 をもち、`body.value` に地図上の点、ロボットの位置と共分散、その点を含む平面図の領域が入ります。

置く場所は**ロボットがいた場所**で、見ていた物の場所ではありません。レーザーとカメラの水平画角を渡すと、フレームのどのあたりかを示した所見（`image_x`、0 から 1）は、その方向でレーザーが当たった点に置きます。

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 70 --findings findings.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output notes.json
```

ロボット上のカメラの位置は、記録の座標変換か、`--camera-mount X,Y,YAW`（メートルと度）から取ります。`place_from` は `laser` か `robot` で、レーザーを使わなかったときは `place` に理由が入ります。

所見を黙って捨てることはありません。置けなかったものは、文章と理由を添えて一覧にし、終了ステータスを 1 にします。

| 理由 | 意味 |
|---|---|
| `invalid`、`duplicate_id` | 文章や ID がない、時刻が逆、同じ ID が 2 回ある |
| `outside_recording` | 記録の終わりより後まで続いている |
| `not_shown` | `frame_seconds` のフレームを返していない、または所見の時間の外にある |
| `no_pose` | ロボットの位置が記録からわからない |
| `outside_drawing` | 場所が図面の外にある |

別の記録や別の版についての所見、別の図面から作った地図、地図と違う座標系の位置は、全体を断ります。

## Rust から使う {#api}

```rust
use document_svg::motion::video::{ReadRequest, VideoLimits};
use document_svg::robotlog::{Options, RobotLog};

let options = Options { pose: Some("/amcl_pose".into()), ..Options::new("/camera/image_raw/compressed") };
let mut log = RobotLog::open("run.mcap".as_ref(), &options)?;
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 1.5, "end_seconds": 5.0, "frames": {"fps": 1}
}))?;
let read = log.read(&request, &VideoLimits::default())?;
```

`annotate_findings` は `docsvg robotlog findings` と同じことをし、`topics` は記録のトピックを一覧にします。MCP のツールはまだありません。

## 確かめていないこと {#unverified}

小さな合成の記録で確かめました。一部は MCAP 公式ライブラリで書いたものです。ロボット、ROS、API キー、ネットワークは使っていません。次のことは確かめていません。

- 実際のロボットの記録と、非常に大きな記録。
- お使いのロボットで、カメラの時計と自己位置推定の時計が合っているか。`--metadata` が比べるのは、それぞれと記録側の時計だけです。
- 提供元のサーバー側の `video_read` が、この種の動画をどう扱うか。
- モデルの `image_x` が、見た物とどれだけ合うか。レンズの歪みは補正しません。

## 落とし穴 {#pitfalls}

> [!WARNING]
> **点の正しさは自己位置推定しだいです。** 位置を見失ったロボットは、間違った位置を自信ありげに記録します。所見をもとに動く前に、共分散と前後のフレームを見てください。

> [!WARNING]
> **記録側の時計では遅れが見えません。** stamp を使わない場合、届くまでに 300 ミリ秒かかった画像は、300 ミリ秒後の位置と結び付きます。秒速 1 m なら 30 cm のずれです。

> [!WARNING]
> **レーザーが見るのは一つの高さだけです。** その方向で、スキャナーの高さにある物に当たります。パレットの奥の壁や、手前の机の脚かもしれません。

> [!WARNING]
> **記録には人や場所が映っています。** docsvg は何も送りませんが、アプリが `reads/` のフレームをモデルへの要求に入れれば、手元を離れます。

## 関連ページ {#related}

- [失敗の仮説を試す](failure-hypotheses.md): 記録された走行が失敗した理由を、シミュレーションで試す。
- [巡回の記録から地図の更新案を作る](map-updates.md): レーザーで確かめた違いと、新しい地図の案。
- [平面図からロボットの地図へ](spatial.md): 所見を置くのに使う校正と地図。
- [SVG のモーションを動画としてモデルに見せる](video-read.md): 同じ要求に SVG から答える。
- [アンカーと注釈](annotations.md): 注釈の契約とレビュー。
- [コマンドライン](cli.md): `docsvg` のすべてのコマンド。
