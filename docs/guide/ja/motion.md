# SVG 素材のモーション

docsvg は静止 SVG に、あとから直せる動きを付けます。ロゴが組み上がる動き、待機・成功・失敗の 3 状態を持つアイコン、横から入ってくるテロップなどです。

動きは SVG とは別の JSON ファイルに書き、SVG の要素 ID に結び付けます。SVG の色を変えても文字を差し替えても動きはそのまま効きます。部品の ID を変えたり素材を差し替えたりすると、`docsvg motion validate` が解決しなくなった結び付きを挙げます。状態ごとに、Web 向けのアニメーション SVG か、アプリやゲーム向けの Lottie に書き出せます。docsvg が描くコマは、ブラウザが再生するのと同じ時間評価から作られます。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を参照。
- 動かす部品に ID がある静止 SVG（例: `<g id="mark">`）。単独で動かしたい部品は、それぞれのグループに入れておきます。
- 手で書くときやモデルに書かせるときのスキーマ。`docsvg motion schema` で `schemas/motion-1.0.schema.json` を出力できます。

## ロゴを動かす {#quick}

リポジトリの fixture に、ロゴ、アイコン、日本語のテロップとその動きがあります（`tests/fixtures/motion/`）。

```bash
docsvg motion validate logo.svg logo.motion.json
docsvg motion frames logo.svg logo.motion.json --output frames --at 0,0.5,1,2
docsvg motion export logo.svg logo.motion.json --output logo-animated.svg
docsvg motion export logo.svg logo.motion.json --output logo.json --format lottie --state idle
```

モーション文書は、素材の ID を `bindings` に挙げ、`states` で動かします。

```json
{
  "motion": "1.0",
  "timeBase": "seconds",
  "units": {"time": "s", "length": "user", "angle": "deg"},
  "fps": 30,
  "bindings": {"mark": {"origin": [60, 60]}, "word": {}},
  "initial": "assemble",
  "states": {
    "assemble": {"duration": 2, "next": "idle", "tracks": [
      {"target": "mark", "property": "scale", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-out"}, {"time": 1, "value": 1}]},
      {"target": "word", "property": "opacity", "keyframes": [
        {"time": 0.5, "value": 0}, {"time": 1.5, "value": 1}]}
    ]},
    "idle": {"duration": 2, "loop": true, "tracks": [
      {"target": "mark", "property": "rotate", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-in-out"}, {"time": 1, "value": 10, "easing": "ease-in-out"}, {"time": 2, "value": 0}]}
    ]}
  }
}
```

## 素材・動き・アプリの状態 {#format}

3 つを分けて持ちます。

| 部分 | 場所 | 中身 |
|---|---|---|
| 素材 | SVG | 形、色、文字。コードは実行しません。スクリプトとイベントハンドラーは報告し、どの書き出しにも含めません。 |
| 動き | `bindings` と `tracks` | どの要素（ID）を、どの点を中心に、どのキーフレームとイージングで動かすか。 |
| アプリの状態 | `states`、`initial`、`transitions` | `idle`、`success`、`error` などの名前付きクリップと、どのホストイベントでどの状態へ移るか。 |

トラックは、結び付けた要素 1 つの 1 つの属性を動かします。

| 属性 | 値 | 単位 |
|---|---|---|
| `translate` | `[x, y]` | 要素自身の `transform` の内側のユーザー単位 |
| `rotate` | 数値 | 度。正の値は画面上で時計回り |
| `scale` | 数値か `[x, y]` | 倍率。1 が描かれたまま |
| `opacity` | 数値 | 0（透明）から 1。要素自身の opacity を置き換える |

回転と拡縮は、結び付けの `origin` を中心にします。要素の内側の単位で `[x, y]` を書くか、`center` で描画範囲の中央を指定します。キーフレームの `easing` は次のキーフレームまでの動き方です。`linear`（既定）、`ease`、`ease-in`、`ease-out`、`ease-in-out`、`hold`、または 4 つとも 0〜1 の `{"cubicBezier": [x1, y1, x2, y2]}`。形状の変形、リグ、エフェクトは 1.0 には含めません。

## 時刻と境界 {#timing}

ある秒のコマがどこでも同じになるよう、規則を明記しています。

- 時刻は状態の始まりからの秒数です。キーフレームの時刻は 0 から状態の `duration` までで、前より後でなければなりません。
- キーフレームちょうどの時刻には、そのキーフレームの値が出ます。`hold` は次のキーフレームの時刻まで値を保ち、そこで切り替わります。
- 最初のキーフレームより前は最初の値、最後より後は最後の値です。
- ループしない状態は、`duration` 以降その終わりの値を保ちます。`next` があれば、終わったときにプレイヤーがその状態へ移ります。
- `"loop": true` の状態は、秒 `t` に `t` を長さで割った余りの時刻を表示します。ちょうど長さの時刻には、始まりに戻った姿が出ます。

壁時計や乱数には依存しません。同じ文書、素材、秒からは常に同じコマが出ます。

## アプリの状態とホストのイベント {#states}

素材はクリックを待ち受けません。ホスト（Web ページ、アプリ、ゲーム）がイベントを渡し、`transitions` が行き先を決めます。`"from": "*"` はどの状態にも一致します。

```json
"transitions": [
  {"from": "idle", "event": "succeed", "to": "success"},
  {"from": "*", "event": "reset", "to": "idle"}
]
```

Rust では `Player` がこれに従います。`send("succeed")` で状態を切り替えて 0 秒から始め、`advance(秒)` で時間を進めて `next` をたどり、`sample()` で結び付けた要素すべての位置を返します。

## 速さ・動きの大きさ・色・文字 {#edit}

どれも結び付きを保つので、変更後も動きはそのまま効きます。

```bash
docsvg motion export caption.svg caption.motion.json --output caption-fast.svg \
  --speed 2 --amplitude 0.5 --recolor "#14213d=#7b1e3c" --text name="佐藤 太郎"
```

- `--speed 2` は 2 倍速です。長さとキーフレームの時刻がすべて半分になります。
- `--amplitude 0.5` は動きを半分にします。移動と回転は半分、拡縮は 1 からの離れ方が半分になります。opacity は変わりません。
- `--recolor 元=先` は、属性、style 属性、スタイルシートの塗り・線・グラデーションの停止色・flood の色のうち `元` と等しいものを変えます。
- `--text ID=文字` はテキスト要素の文字を差し替えます。ID と属性は残ります。

Rust では `Motion::set_speed`、`Motion::set_amplitude`、`recolor`、`replace_text` です。素材の部品の ID が変わったときは、`Motion::rename_target` で結び付きを移します。

## コマとプレビュー {#frames}

`docsvg motion frames` は時刻ごとに PNG を 1 枚書きます。素材が何も描かない所は透明です。`--at` を省くと、終わりまで `1/fps` 秒ごとに描きます（ループする状態は、始まりと同じ姿になる終わりの時刻を含めません）。

コマは書き出しと同じアニメーション SVG から、`docsvg media` や `docsvg check --at` と同じ評価器で描きます。その SVG を再生するブラウザと docsvg のコマは、同じキーフレームを同じ境界の規則とイージング曲線で読むので、プレビューと描いたコマが一致します。コマは描くマシンのフォントを使います。日本語を描くには日本語フォント（Noto Sans CJK など）を入れてください。

### 編集やレビューに使うコマの索引 {#frame-index}

`docsvg motion frames caption.svg caption.motion.json --output review --at 0.4001,0.4002,1 --index`

新しい空のフォルダーを使います。`--index` はすべての PNG の書き込み後にだけ `frames.index.json`（スキーマ `document-svg/motion-frame-index`、版 `1.0`）を公開します。中断時は途中の PNG が残ることがあるため、別の空のフォルダーで再実行してください。索引のあるフォルダーには、索引なしで再実行しても上書きしません。

ファイル名は秒数を丸めます。各コマの `sequence`（1 始まり）、`seconds`（秒数）、`png`（相対パス）、`sha256`（ファイルのハッシュ）を使ってください。`--at` は指定順と重複を保ちます。省略するとモーションの fps を使い、`--fps 24` などで変更できます（`--at` と併用不可）。時刻は編集後の状態を描いた瞬間であり、動画の PTS や表示区間ではありません。索引には入力 2 ファイルのハッシュ、状態、ループ、キャンバス、置換した文字を含む描画設定と注意事項が入ります。共有前に内容を確認してください。動画のエンコードや外部への送信は行いません。

索引の形式は `schemas/motion-frame-index-1.0.schema.json`（`docsvg motion schema --frame-index`）です。`seconds` は描いた時刻を正確に読み戻せる最短の十進表記で書くため、その値を `--at` に渡すと同じ PNG になります。`--fps 3` の 2 コマ目は名前では `0.333s` ですが、索引では `0.3333333333333333` です。`sampling` は等間隔なら `{"mode":"fps","fps":…,"source":"motion"|"override"}`、`--at` なら `{"mode":"explicit"}` で、明示時刻からフレームレートや動画の長さを決めることはありません。`generator` は描いた docsvg の版です（画素は入っているフォントでも変わります）。`edit_notes` には色を置き換えた箇所の数など、各編集の結果が入ります。`--index` を付けなければ PNG の名前・画素・出力は変わりません。

### 指摘をフレーム索引と照合する {#review}

上の索引からひな形を作ります。空の `observations` 配列に次のオブジェクトを入れてから、2 つ目のコマンドを実行します。

```bash
docsvg motion review caption.svg caption.motion.json review/frames.index.json --template > notes.json
docsvg motion review caption.svg caption.motion.json review/frames.index.json notes.json
```

```json
{"start_seconds":0.4001,"end_seconds":0.4002,"element_id":"label","evidence":"名前がプレートからはみ出す","review_state":"pending"}
```

開始時刻を含み、終了時刻は含めないため、例では 1 コマ目だけが一致します。順序と重複を保ち、最寄りのコマ、ループ、フレームレートからの推定はしません。一致とは元の SVG に対応可能な ID が一つあり、区間にサンプルがあることです。実際に見えるとは限りません。ID の省略・重複・不一致、定義内の要素、サンプルのない区間は `unresolved`、索引・SVG・モーションのバイト列の変更は `stale` とし、古い版にはリンクしません。いずれも終了コードは 1 です。

扱う時刻は `index_sample_seconds` のみで、動画の PTS は使えません。SHA-256 で照合しますが、真正性や PNG・動画本体は検査せず、索引のパスも開きません。指摘（1～128 件、ファイル全体で 1 MiB 以下）と任意の修正案 `suggested_edit` は分けます。`review_state` は `pending`、`accepted`、`rejected` のいずれでも変更を適用しません。ローカルで JSON を標準出力に返します。

#### 動画を見ながら付けた指摘 {#review-video}

エンコードした動画を見て付けた指摘の時刻は、動画の時刻です。指摘の区間の両端を、その時刻に動画が表示しているフレームの索引サンプルに置き換えてから、上のように照合します。索引の PNG を索引の順に固定フレームレートでエンコードした動画なら、*k* 番目のフレームは *k* 番目のサンプルの `seconds` から表示されます。CI の `motion-mp4.yml` が合成の MP4 1 本でこれを確かめます（`scripts/check-motion-mp4.py`。ffmpeg と ffprobe が要りますが、docsvg 自体は使いません）。各フレームの表示時刻がサンプルの `seconds` と一致してその PNG と同じ画素を持つこと、`label` への 0.45〜0.7 秒の指摘がサンプル 5〜7 に結び付くこと、綴りを誤った ID は `unresolved` のままになること、素材の版が変わると `stale` になることです。時刻を詰めた・切った・別のフレームレートでエンコードした動画では、この対応が崩れます。docsvg は動画を読んでそれを調べることはしません。

## 書き出し: アニメーション SVG と Lottie {#export}

書き出しは 1 回に 1 つの状態です。動かしたもの、落としたもの、違う描き方にしたものを報告します。どちらも完全な再現とは言いません。

| 効果 | アニメーション SVG（SMIL） | Lottie JSON |
|---|---|---|
| 移動・回転・拡縮・opacity | 可。`<animateTransform additive="sum">` と `<animate>` | 可。動く部品ごとのヌルレイヤーが動きを持ち、opacity はシェイプレイヤーに付く |
| イージングと `hold` | `keySplines`。hold は長さ 0 の段差 | ベジェの入出ハンドル、hold キーフレーム |
| 文字 | 文字のまま。閲覧側のフォントで描く | 書き出したマシンのフォントでアウトライン化。編集できる文字ではなくなる |
| グラデーション | 保つ | 停止色の平均の単色（報告） |
| `clip-path` | 保つ | 1 段までマスクにする。動く部品の外側に掛けたクリップは Lottie では一緒に動く（報告） |
| マスク、フィルター、ブレンドモード、画像 | 保つ | 省く（報告） |
| 素材がもともと持つ CSS `@keyframes` | 動きと並んで再生され続ける | 省く |
| スクリプトとイベントハンドラー | 省く | 省く |
| アプリの状態 | 1 ファイルに 1 状態 | 1 ファイルに 1 状態。状態機械はない |
| ループ | `repeatCount="indefinite"` | プレイヤーの設定。ファイルにループの指定はない |

出力名が `.json` なら Lottie、`--format` で明示もできます。動画出力はありません。コマを描いて手持ちのツールでエンコードしてください。

## 再生できる場所 {#support}

| 再生先 | アニメーション SVG | Lottie |
|---|---|---|
| Chrome、Edge、Firefox、Safari（デスクトップとモバイル） | `<img>`、`<object>`、インライン SVG で再生 | lottie-web や dotLottie のプレイヤーで再生 |
| iOS・Android アプリ | ネイティブの画像表示では動かない。Web ビューを使う | lottie-ios、lottie-android |
| ゲーム・ネイティブエンジン | 対応はまれ | Skottie（Skia）、rlottie、エンジンのプラグイン |
| 配信オーバーレイ（OBS のブラウザソース） | 再生 | Web プレイヤーのページで再生 |
| PNG・PDF・Office のコピー | 最初の瞬間の静止画だけ | 読まない |

ブラウザと Lottie のプレイヤーはリアルタイムに再生します。docsvg 自身のコマ描画は CPU で行うプレビュー・確認・動画パイプライン向けで、リアルタイムのプレイヤーではありません。

## 上限 {#limits}

どの呼び出しにも上限があります。状態は 600 秒まで、1 回の呼び出しで 120 fps・3,600 コマまで、トラック 4,096、キーフレーム 100,000、コマは 1 辺 8,192 ピクセル・1,670 万ピクセルまで、1 コマ約 512 MiB、素材 32 MiB、モーションファイル 4 MiB、書き出し 64 MiB まで。Rust では `Limits` で設定し、別スレッドから立てた `Cancel` で `render_frames` を次のコマの前に止められます。

## モデルが作る動き {#adapters}

プロンプトからの動き生成、目標動画の作成、微分可能レンダリングによる形状の当てはめは docsvg の外、`MotionAdapter` インターフェースの向こうで行います。コアは検査だけを担います。`adapter::propose` はアダプターの返答をモーション文書として読み、素材と照合します。存在しない ID を結び付けた提案、上限を超えた提案、JSON でない返答は報告され、再生されません。アダプター同士を比べられるよう、結び付き、トラック、キーフレーム、バイト数も数えます。時間はホストが測ります。

`FakeAdapter` はモデルなしで、プロンプトのキーワードから答えます。CI でも全体をオフラインで通せます。

```bash
docsvg motion draft icon.svg --prompt "成功したら弾む" --state success --duration 0.8 --id check --output draft.json
docsvg motion validate icon.svg draft.json
```

## Rust と MCP から使う {#api}

```rust
use document_svg::motion::{self, Cancel, FrameOptions, Limits, Motion};

let asset = std::fs::read_to_string("logo.svg")?;
let motion = Motion::from_json(&std::fs::read_to_string("logo.motion.json")?)?;
let report = motion::validate(&motion, &asset, &Limits::default());
assert!(report.ok(), "{}", report.summary());
let at_one = motion::sample(&motion, None, 1.0)?;
let svg = motion::export_svg(&motion, &asset, Some("idle"), &Limits::default())?;
let lottie = motion::export_lottie(&motion, &asset, None, &Limits::default())?;
motion::render_frames(&motion, &asset, &FrameOptions::default(), &Limits::default(),
    &Cancel::new(), |frame| { std::fs::write(format!("f{}.png", frame.index), &frame.png).ok(); Ok(()) })?;
```

MCP では `animate_svg` ツールが `action`（`validate`、`sample`、`frames`、`export`）、素材の `svg` か `path`、動きの `motion` か `motion_path`、それに速さ・動きの大きさ・色・文字の変更を受け取ります。ディスクには何も書かず、書き出しはテキストで返します。

モデル自身に秒・fps・サイズ・切り出しを選ばせて動きを見せるには、`docsvg motion read` か `read_motion_video` ツールで状態を動画として読ませます。[SVG のモーションを動画としてモデルに見せる](video-read.md)を見てください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **ID を変えないでください。** 動きは ID で部品を見つけます。書き出しのたびに ID を付け直すデザインツールでは、結び付きがすべて切れます。`docsvg motion validate` はそれぞれを挙げ、いちばん近い ID を示します。

> [!WARNING]
> **文字の origin は数値で書いてください。** `"origin": "center"` は描いた素材で測るので、文字はその場のフォントで変わります。数値ならどこでも同じ点を中心に回ります。

> [!WARNING]
> **Lottie は一部だけです。** Lottie を書き出すたびに `dropped` の行を読み、描いたコマと見比べてから使ってください。

> [!WARNING]
> **行き過ぎる曲線は受け付けません。** SMIL の `keySplines` は 0〜1 の外に出られないので、back-out のような `cubicBezier` は検査でエラーになります。目標を越えるキーフレームを足してください。

## 関連ページ {#related}

- [参考動画に SVG の動きを合わせる](motion-fit.md): モデルが提案したキーフレームを動画と比べて直す。
- [SVG のモーションを動画としてモデルに見せる](video-read.md): 状態をエンコードせずに動画としてモデルに読ませる。
- [AI プロンプト向けの SVG](ai.md#code-media): すでに動く SVG を `docsvg media` と `check --at` で再生する。
- [コマンドライン](cli.md#ai): エージェント向けのコマンド一覧。
- [Web で SVG を使う](web.md): ページで SVG を安全に表示する。
- [Rust](rust.md): `motion` モジュールを含むライブラリ。
