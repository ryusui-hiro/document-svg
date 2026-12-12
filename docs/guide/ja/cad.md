# CAD、PCB、3D

docsvg は CAD 図面、3D モデル、プリント基板、加工データを SVG として描画するので、それを作ったソフトウェアがなくても誰でも見られます。

図面やモデルは、ふつうはそのソフトウェアがないと中を見られません。SVG の表示があれば、レビュー担当者、顧客、Web ページが部品、間取り図、基板を見られます。このガイドでは、各種類のファイルが何になるか、何が省かれるかを説明します。

![サンプルの DXF 間取り図を SVG に変換したもの。レイヤーごとに色が分かれています](https://ryusui-hiro.github.io/document-svg/assets/samples/dxf/page-0001.svg)

## 始める前に {#before}

- docsvg か、いずれかのパッケージがインストールされていること。[インストール](installation.md)を見てください。
- 例を試すには、`samples/source/` のファイルがあるリポジトリのチェックアウト。

## 各種類のファイルが何になるか {#mapping}

| 入力 | 拡張子 | 表示 | SVG から戻す |
|---|---|---|---|
| 2D の図面 | `.dxf`（ASCII とバイナリ）, `.dwg` | 図面を座標どおりに描画し、レイヤーごとに 1 つのグループにします | `.dxf`（AutoCAD R12） |
| ソリッドとサーフェスのモデル | `.step`, `.stp`, `.iges`, `.igs` | エッジと曲線の等角ワイヤーフレーム | `.step`, `.iges` |
| 建物（BIM） | `.ifc`, `.ifcxml`, `.ifczip` | 建物の要素に陰影を付けた等角図 | なし |
| メッシュと 3D プリント | `.stl`, `.obj`, `.ply`, `.3mf`, `.off`, `.gltf` | 陰影を付けた等角図 | `.stl`, `.obj`, `.ply`, `.3mf`（押し出し） |
| プリント基板 | `.gbr` と Gerber のレイヤーの拡張子, `.drl`, `.kicad_pcb` | 銅箔、パッド、ドリル穴、外形を上から見た図 | Gerber, Excellon |
| 加工 | `.gcode`, `.nc`, `.plt`（HP-GL） | 工具の経路とペンの動き | G-code, HP-GL |
| シミュレーションのメッシュ | `.vtk`, `.msh`, `.su2`, `.inp`, `.bdf` など | メッシュの輪郭。フォーマットによってはファイル内の値で色分けします | `.vtk`, `.msh` |
| 点群 | `.e57`, `.las`, `.pcd`, `.pts`, `.xyz` | 等角図の中の点 | なし |

サンプルで試してください。

```bash
docsvg samples/source/sample.dxf --output out/plan
docsvg samples/source/sample.step --output out/part
docsvg samples/source/sample.ifc --output out/building
docsvg samples/source/sample.gbr --output out/board
```

## DXF と DWG {#dxf}

DXF はすべて読み込みます。線、円弧、円、ポリライン、スプライン、ハッチング、位置揃え付きのテキスト、ブロック（`INSERT`）、寸法を、レイヤーの色と線種で描画します。フリーズしたレイヤーと非表示のレイヤーは省きます。

各レイヤーは独立した SVG のグループになるので、Web ページで CSS を使ってレイヤーを表示したり隠したりできます。

```html
<style>
  .plan #layer-FURNITURE { display: none; }
</style>
<div class="plan"><!-- inline the converted SVG here --></div>
```

グループの `id` は `layer-` にレイヤー名を付けたもので、`data-semantic-role` には `cad:layer:` にレイヤー名を付けたものが入ります。

DWG の図形を実際に読み込めるのは、Release 11/12（`AC1009`）形式だけです。線、円弧、円、ポリライン、ソリッド、テキスト、ブロック、寸法を読み込みます。ほかのバージョンの DWG では、図面の代わりにファイルのヘッダー情報のプレビューを出します。全体を見たい場合は、CAD ツールで DXF として保存してください。

## STEP と IGES {#step}

モデルは等角のワイヤーフレームとして描画します。各面のエッジで、円、楕円、トリムした曲線、複合曲線、NURBS も含みます。部品の形ははっきりわかりますが、陰影付きや隠線処理をした描画ではありません。色と材質も表示しません。

## SXF (P21) 図面 {#sxf}

`FILE_SCHEMA` が `ASSOCIATIVE_DRAUGHTING`（AP202。公共工事の電子納品で使う SXF の P21 形式）の Part 21 ファイルは、モデルではなく図面です。拡張子（`.p21`、`.stp`、`.step`）にかかわらず、ワイヤーフレームではなく用紙寸法の図面として描画します。ビューの原点・回転・縮尺を保ち、レイヤーはグループになり、`\X2\...\X0\` などの Part 21 エスケープで書かれたラベルは日本語の文字として出力します。部分図は用紙上に置かれた箇所ごとに、それぞれの位置・回転・縮尺で描きます。配置できない部分図は ID とともに `conversion.json` に記録し、ページを部分プレビューとして示します。

読み取る範囲は自作のテスト図面でだけ確かめたもので、SXF の仕様書や公開サンプル図面とは照合していません。寸法、記号、ハッチング、楕円、スプラインなど範囲外の要素は描画せず、`conversion.json` に種類・件数・用紙ごとに記録し、ページを部分的なプレビューとして示します。用紙寸法、用紙の単位、描ける要素のどれかが読み取れないファイルは変換せず、何も書き出しません。描かずに用紙と要素数だけを確認するには `docsvg inspect-p21 drawing.p21` を実行します。SXF 準拠や電子納品要領への適合の確認ではなく、SFC ファイルは読み込みません。

## IFC {#ifc}

IFC の建物モデルは、要素に陰影を付けた等角図として描画します。壁、スラブなど、テッセレーションや押し出しの形状を持つ製品を、モデルが指定する位置に配置します。表示しないものはレポートに書かれます。

```text
IFC materials, object properties, units, georeferencing, and project hierarchy are not displayed; mesh geometry is shaded with a neutral preview style
```

## メッシュ {#meshes}

STL、OBJ、PLY、3MF などのメッシュは、簡単な陰影を付けた等角図として描画するので、部品の形が読み取りやすくなります。点だけの PLY ファイルは色を保ちます。

`reverse` で逆方向にも変換できます。SVG の輪郭を押し出して、3D プリントできるメッシュにします。ロゴや看板を STL にしたいときに便利です。

```bash
docsvg reverse logo.svg --output logo.stl
```

レポートには `SVG vector contours were extruded into a 3D printable STL triangle mesh` と書かれます。

## 基板と加工 {#pcb}

Gerber（RS-274X）のレイヤーはアパーチャとフラッシュで、Excellon のファイルはドリル穴として、KiCad の基板は配線、パッド、外形、塗りつぶしたゾーンとして描画します。G-code は工具の経路を、HP-GL はペンの動きを表示します。基板や加工データを製造先や工作機械に送る前に、目で手早く確認できます。

## 単位と縮尺 {#units}

図面はページに収まるように拡大縮小します（SXF の用紙は用紙寸法のままです。[SXF (P21) 図面](#sxf) を参照）。ファイルで宣言された単位は縮尺に使わないので、1:1 で印刷するには元のファイルから縮尺を計算する必要があります。目的は見るための図であり、寸法を測るための図面ではありません。図面の輪郭から実寸の部品を作るには [`docsvg fabricate`](fabrication.md) を使います。

## 決して行わないこと {#safety}

CAD ファイルは、ほかのファイルを参照したり、スクリプトを含んだりすることがあります。docsvg は渡されたファイルだけを読みます。外部参照、リンクされたモデル、画像、ライブラリ、マクロを開いたり実行したりはしません。サイズの上限は、すべてのファイルと、`.ifczip` や `.3mf` などのアーカイブの中のすべてのパートにかかります。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **寸法を測る図面ではなく、見るための図。** 図面はページに収まるように拡大縮小し、宣言された単位は縮尺に使いません。[単位と縮尺](#units)を見てください。

> [!WARNING]
> **ほとんどの DWG ファイルはヘッダー情報しか表示されない。** 実際の図形を読み込めるのは、Release 11/12（`AC1009`）形式の DWG だけです。全体を見たい場合は DXF として保存してください。

> [!WARNING]
> **STEP と IGES はワイヤーフレームになる。** エッジと曲線は描画しますが、陰影、隠線処理、色、材質は描画しません。

> [!WARNING]
> **参照先のファイルは開かない。** 外部参照、リンクされたモデル、画像、ライブラリ、マクロは省きます。[決して行わないこと](#safety)を見てください。

## 関連ページ {#related}

- [対応フォーマット](https://ryusui-hiro.github.io/document-svg/formats.html): CAD、CAM、3D、シミュレーションのすべてのフォーマットとその評価。
- [コマンドライン](cli.md#reverse): SVG を DXF、STEP、STL、G-code に書き戻します。
- [製作](fabrication.md): 輪郭から穴のある板を実寸で作り、検査して読み戻します。
- [document-svg の仕組み](concepts.md): どのフォーマットも同じ種類の SVG になる理由。
- [安全性と上限](https://ryusui-hiro.github.io/document-svg/safety.html): すべてのファイルにかかるサイズの上限。
