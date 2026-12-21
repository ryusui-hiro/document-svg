# 製作：輪郭から部品へ

`docsvg fabricate` は SVG や DXF の図面の閉じた輪郭から、指定した厚さで丸い貫通穴のある板を実寸で作り、書き出したファイルをすべて読み戻して確かめます。

結果は製作データ `fabrication.json` です。輪郭の出どころ、単位と縮尺、輪郭そのもの、指定した値、モデルの提案、実際に行った作成操作を分けて持ちます。値を変えると、図面を開かずにその作成操作から部品を作り直します。あわせて、印刷用のメッシュ（STL、OBJ）、切断用の 2D 輪郭（DXF）、見るための絵（SVG）を書き出します。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を見てください。
- 輪郭が閉じた図面。SVG のパスと図形、または DXF のポリライン、円、円弧、端どうしがつながる線分です。文字は先にパスに変換してください。
- 実寸。図面が宣言している（SVG の `width` が `mm`、`cm`、`in`、DXF の `$INSUNITS`）か、縮尺か幅を指定します。

## 板を作る {#quick}

```bash
# mm で描いた 120 x 60 mm の板を厚さ 3 mm で、左下の角から 20 mm の位置に直径 6 mm の穴をあけて作る
docsvg fabricate plate.svg --output out --thickness 3 --hole 20,20,6

# 画面サイズで描いたロゴを幅 120 mm、厚さ 5 mm にして、STL、OBJ、DXF で書き出す
docsvg fabricate logo.svg --output logo --width 120 --thickness 5 --formats stl,obj,dxf,svg

# 同じ部品を厚さ 8 mm で、図面を読まずに作成操作から作り直す
docsvg fabricate --plan out/fabrication.json --set thickness=8 --output out-8mm
```

コマンドは、部品の寸法、すべての検査結果、ファイルごとの用途、許容誤差の中で読み戻せたかを表示します。

```text
Part: 120.0000 x 60.0000 x 3.0000 mm, 1 body, 2 hole(s), volume 21365.2365 mm^3
- Warning dxf-r12-units [profile.dxf]: DXF R12 tools may ignore or drop unit headers. Import as mm (fabrication.json frame.unit) and verify dimensions.
Wrote fabrication.json (operation-history, fabrication-json): not read back
Wrote part.stl (mesh, stl): read back within tolerance
Wrote profile.dxf (profile2d, dxf): read back within tolerance
Wrote preview.svg (visual-preview, svg): not read back
Status: ok
```

終了ステータスは、すべてのファイルが許容誤差の中で読み戻せたときに 0、部品を作らなかったときや読み戻しが合わなかったときに 1 です。どちらの場合も理由は `fabrication.json` にあります。`--json` は製作データ全体を出力します。

AI エージェントからは `docsvg mcp` の `fabricate_profile` ツールで、Rust からは `document_svg::fabrication::fabricate` で同じことができます。

```rust
use std::path::Path;
use document_svg::fabrication::{HoleSpec, PlanOptions, fabricate};

let options = PlanOptions {
    thickness: 3.0,
    holes: vec![HoleSpec { x: 20.0, y: 20.0, diameter: 6.0 }],
    ..PlanOptions::default()
};
let document = fabricate(Path::new("plate.svg"), Path::new("out"), &options, None)?;
```

## 3D プリンターのスライサーに渡す {#3mf}

```bash
docsvg fabricate plate.svg --thickness 3 --formats 3mf --output print
```

`print/part.3mf` をスライサー（PrusaSlicer、Bambu Studio、Cura など 3MF を読めるもの）で開きます。STL と違って 3MF はモデルに単位（`fabrication.json` の `frame.unit`）を書くので、スライサーがミリかインチかを推測せずに済みます。メッシュは `part.stl` と同じ閉じたソリッドで、部品の単位、Z が上、底面は z = 0 です。ほかのメッシュと同じく、`docsvg` の 3MF リーダーで読み戻して検査します。

## Blender に部品を読み込む {#glb}

```bash
docsvg fabricate plate.svg --thickness 3 --formats glb --output prop
docsvg fabricate --plan prop/fabrication.json --set thickness=6 --output prop-6mm
```

Blender の「ファイル → インポート → glTF 2.0」で `prop/part.glb` を開きます。配置後の点 `(x, y, z)` を `(x, z, -y)` に回転してメートルに換算し、鏡像化や原点の移動はしません。読み戻し時は逆変換し、単精度のメッシュを元の許容差で検査します。既定の出力は STL、DXF、SVG のままです。

ノードの `extras` には元図面の SHA-256 と `fabrication.json` 内の輪郭・作成操作への参照を記録し、ローカルパスや図面本体は含めません。単一部品の `partId` はパラメーターを変えても同じですが、図面のバイト列が変わると変わります。GLB 自体はパラメトリック CAD ではないので、再生成用に作成履歴を残してください。

| `extras` のキー | 値 |
|---|---|
| `partId` | `sha256:<元図面の SHA-256>#part` |
| `sourceSha256` | 作成履歴の元になった図面の SHA-256 |
| `recipe` | `fabrication.json` |
| `contours`、`operations`、`creationOperation` | 作成履歴内を指す JSON Pointer：輪郭、すべての操作、立体を作った押し出し |
| `frameUnit`、`origin` | 作成履歴の単位と原点 |
| `placedAxes`、`metresPerUnit` | glTF の各軸の由来（`["x", "z", "-y"]`）と倍率：glTF = (x, z, −y) × `metresPerUnit` |

作成履歴の座標系に戻すには (x, −z, y) をとって `metresPerUnit` で割ります。鏡像ではなく回転なので、面の向き（頂点の巡回順）は保たれ、外向きのままです。ファイルには位置と頂点番号だけのメッシュが 1 つ入り、外部 URI、拡張、マテリアル、テクスチャ、法線、アニメーションは含みません。docsvg のテストは、テストで確かめられる glTF 2.0 の規則（ヘッダー、チャンク長とパディング、バッファーとビューの長さ、アクセサーの min/max、頂点番号の範囲）に照らし、独自に読み戻して検査します。さらに CI では、このテストの板を mm、インチ、厚さを変えた再生成の 3 通りで書き出し、Khronos glTF Validator でエラーも警告も 0 件であることを確かめます（`scripts/validate-glb.cjs`）。同じジョブで、各ファイルを Blender 自身の glTF 読み込み（Blender 5.3.1、`bpy` モジュール）で開き、Blender が作った部品を確かめます（`scripts/check-glb-blender.py`）。`part` という名前のオブジェクトが 1 つで、ノードの `extras` がカスタムプロパティになっていること、大きさ、すべての角があって鏡像の角がないこと、穴の中心と半径、閉じたメッシュで面が材料の外を向いていること、体積です。手元のファイルも、このスクリプトを Blender の Python で動かせば同じように確かめられます。

## 寸法、単位、軸 {#units}

SVG の `px`、`pt`、単位なしの長さは画面やページの単位で、物理的な寸法ではありません。docsvg はこれを寸法として扱いません。寸法の出どころは `frame.scale_status` に記録します。

| `scale_status` | 条件 | すること |
|---|---|---|
| `declared` | SVG のルートの `width`/`height` が `mm`、`cm`、`in`、または DXF が `$INSUNITS` を宣言している | なし |
| `specified` | `--scale`（図面の 1 単位あたりの部品の単位） | なし |
| `fit-width` | `--width`：輪郭をその幅に縦横同じ比率で拡大縮小 | なし |
| `estimated` | `--assume-css-units`：1 インチ 96 px とみなす。推定であることを警告します | 切る前に寸法を確かめる |
| `required` | 上のどれでもない | `--scale` か `--width` を指定する。何も作りません |

`--unit` で部品の単位を選びます（`mm`、`cm`、`m`、`in`。既定は `mm`）。部品の x は図面の x、y は上向きなので、y が下向きの SVG は y 方向に反転します。z は押し出しの向きで、0 から厚さまでです。`--origin` は (0, 0) を輪郭の左下（既定の `bbox-min`）、中心（`bbox-center`）、図面自身の原点（`source`）に置きます。穴の位置はこの座標で指定します。SVG の変換（拡大縮小、回転、入れ子のグループ、ルートの `viewBox`）はすべて適用してから測ります。

`--tolerance`（既定 0.01 mm）は、曲線を折れ線にするときの誤差と、測った値と指定値の差の上限です。丸い輪郭（SVG の円、DXF の円）は円と認識し、その許容誤差で真円として切ります。

## 検査すること {#checks}

輪郭は包含関係で入れ子にします。輪郭の中の輪郭は穴、穴の中の輪郭は島です。次の場合は何も作らず、理由と、それが来た要素やエンティティを `fabrication.json` に書きます。

| コード | 意味 |
|---|---|
| `open-contour` | 輪郭が閉じていない（両端が許容誤差より離れている） |
| `self-intersection` | 輪郭が自分自身と交差または接触している |
| `contours-cross` | 2 つの輪郭、または穴と輪郭が交差または接触している |
| `hole-outside-material`、`hole-overlaps` | 穴が材料の外にある、または別の輪郭を丸ごと含む |
| `too-thin`、`feature-too-small` | 壁、すき間、穴が `--min-feature`（既定 0.5 mm、0 で検査しない）より細い |
| `scale-required` | 寸法がわからない |
| `unsupported-geometry` | docsvg が使えない SVG の文字や画像、DXF のスプライン、ブロック、ソリッド。`--skip-unusable` で除外して一覧にします |

許容誤差の中のすき間は閉じ、重なった頂点はまとめ、二重に描かれた輪郭は 1 つとして使います。いずれも `repaired` として報告します。DXF の文字、寸法、ハッチングは注記として無視した一覧に入ります。

## 作成操作と作り直し {#operations}

作成操作は決まった種類だけで、JSON として `operations` に保存します。

| `op` | すること |
|---|---|
| `profile` | 輪郭を id で選んでプロファイルにする |
| `extrude` | プロファイルを +z 方向に `distance` だけ押し出す |
| `hole` | `center` に直径 `diameter` の丸い貫通穴をあける |
| `placement` | 完成した部品を +z 軸まわりに `rotate_deg` 回し、`translate` だけ動かす |

数値は値そのものか、`parameters` の名前を指す `{"param": "thickness"}` です。`--set NAME=VALUE`（MCP ツールでは `set`）でパラメーターを変えると、保存した輪郭と作成操作から部品を作り直し、図面は読みません。輪郭は抽出したときのままで、どのファイルから来たかは `source.sha256` でわかります。

## ファイルとそれぞれの用途 {#outputs}

| ファイル | `capability` | 中身 |
|---|---|---|
| `fabrication.json` | `operation-history` | 作成操作とパラメーター。編集してもう一度実行できます。スキーマは `schemas/fabrication-1.0.schema.json` |
| `part.stl`、`part.ascii.stl`、`part.obj` | `mesh` | 部品の単位で配置済みの閉じた三角形メッシュ。印刷できますが、作成操作やパラメーターは持ちません |
| `part.glb` | `mesh` | メートル単位、Y 軸が上の閉じたメッシュ。glTF 2.0 として読み込みます。 |
| `part.3mf` | `mesh` | 同じ閉じたメッシュを、部品の単位を宣言した 3MF パッケージにしたもの。3D プリンターのスライサー向け |
| `profile.dxf` | `profile2d` | 配置前の 2D 切断輪郭（DXF R12。`$INSUNITS` を設定し、穴はレイヤー `CUT_INNER`、丸穴は円） |
| `preview.svg` | `visual-preview` | 見るための上面図。製作用のファイルではありません |

**DXF の読み込み単位を確認してください。** 元の輪郭と一緒に `fabrication.json` を保管し、入力図面の単位ではなく `frame.unit` を指定します。読み戻しで確認するのは書き出し直後のファイルです。R12 対応ソフトによっては `$INSUNITS` を無視したり、座標を変えずに再保存しても `$INSUNITS` と `$MEASUREMENT` が消えたりします。例えば幅 120 mm の板を `--unit in` で出力すると、幅の値は約 4.724409 です。インチで読み込み、ミリ換算で 4.724409 mm ではなく 120 mm になることを確認します。

メッシュと DXF は、書き出したコードと共通部分のない読み取り器でディスクから読み戻して測ります。幅、奥行き、厚さ、体積、すべての辺が同じ向きの 2 つの三角形をつないでいるか、厚さの半分の断面から得る本体と穴の数、各穴の中心と直径です。比較結果は `result.outputs[].readback` に保存し、許容誤差より大きな差があると状態は `readback-failed` になります。STEP などの B-rep ソリッドは書き出しません（`capabilities.brep` は false）。

## モデルの提案 {#proposals}

モデルはパラメーターと作成操作を提案できます。たとえば「厚さ 5 mm にして、左下に 4 mm の穴を追加」です。

```json
{
  "origin": "model name and version",
  "prompt": "Make it 5 mm thick and add a 4 mm hole at the lower left",
  "parameters": {"thickness": 5, "mount.x": 10, "mount.y": 10, "mount.diameter": 4},
  "operations": [
    {"op": "profile", "id": "profile", "contours": ["c1", "c2"]},
    {"op": "extrude", "id": "extrude", "profile": "profile", "distance": {"param": "thickness"}},
    {"op": "hole", "id": "mount", "target": "extrude", "center": [{"param": "mount.x"}, {"param": "mount.y"}], "diameter": {"param": "mount.diameter"}}
  ]
}
```

`--proposal FILE` はこれを計画とは別に `proposal` に記録し、`--accept-proposal` でそのパラメーターと作成操作を使います。提案はデータです。上の作成操作以外のもの、たとえば CadQuery や OpenSCAD のスクリプトがあると理由を付けて却下し、docsvg がそれを実行することはありません。そうしたコードを使うには、これらの作成操作に置き換えるか、docsvg の外の隔離した実行器で動かして結果だけを持ち帰ってください。認証、モデルの呼び出し、機械の制御も docsvg には含めません。

## モデルの評価（CI の外で） {#live-evaluation}

テストは固定の合成図面と固定の作成操作だけを使い、CI でモデルは動かしません。モデルを測るときは自分で実行します。

1. 寸法がわかっている図面を選び、要求ごとに目標値を書きます（例：「幅 120 mm、厚さ 5 mm、各角から 10 mm に 6 mm の穴」）。
2. 上の形式で提案をモデルに求め、そのまま保存します。
3. `docsvg fabricate DRAWING --proposal PROPOSAL --accept-proposal --output runs/MODEL/CASE` を実行します。
4. パラメーターを変えてもう一度実行し（`--plan runs/MODEL/CASE --set thickness=8`）、結果を編集し直せるかを見ます。

ケースごとに、モデルとそのバージョン、要求、提案が適用できたか（生成の成立率）、依頼した値に対する読み戻しの比較（モデルが言う値ではなく）、パラメーター変更で作り直せたか、失敗したときの却下コードを記録します。プレビューが似ているだけでは成功としません。数えるのは測った比較だけです。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **寸法を宣言していない図面は測らない。** px と pt は画面とページの単位です。`--scale` か `--width` を指定するか、`--assume-css-units` で推定を受け入れて確かめてください。[寸法、単位、軸](#units)を見てください。

> [!WARNING]
> **塗りや線ではなく輪郭。** 形はパスの中心線です。線の太さと塗りの色は使わず、文字はパスに変換する必要があります。接している輪郭は結合せずに却下します。

> [!WARNING]
> **1 枚の板に貫通穴だけ。** プロファイル 1 つ、押し出し 1 つ、丸い貫通穴、配置だけです。止まり穴、面取り、複数の高さ、B-rep の出力はまだありません。

> [!WARNING]
> **プレビューは絵。** 切断は `profile.dxf` から、印刷はメッシュから行ってください。`preview.svg` は見るためだけのものです。

## 関連ページ {#related}

- [CAD、PCB、3D](cad.md): CAD と 3D のファイルを SVG で見る方法と、`reverse` による SVG の押し出し。
- [AI プロンプト向けの SVG](ai.md#assistants): `fabricate_profile` を含む `docsvg mcp` のツール。
- [コマンドライン](cli.md): `docsvg` のすべてのコマンド。
- [Rust](rust.md): Rust から document-svg を呼び出す。
