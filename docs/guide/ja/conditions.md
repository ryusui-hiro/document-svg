# レイアウトを画像生成の条件にする

`docsvg condition` は、SVG のレイアウトを画像生成モデルが空間条件として受け取る画像に変換し、モデルが描いた画像の上に正確な文字とロゴを戻します。

SVG でページを組みます。商品を中央に、見出しを左上に、価格を入れる余白を右下に置きます。`condition export` は選んだ要素を輪郭画像、二値マスク、要素や名前付き矩形ごとに値を持つ ID マスクとして描き、保護する文字とロゴを前景レイヤーとして描き、各ピクセルがページのどこに当たるかを `manifest.json` に記録します。好きなモデルで背景を何案か生成したら、`condition composite` がそれぞれの解像度で保護した前景を重ねます。

## 始める前に {#before}

- `docsvg` が `PATH` にあること。[インストール](installation.md#cli)を見てください。
- 部品に `id` が付いた、動かない SVG ページ。商品、見出し、価格、ロゴなどです。スクリプト、アニメーション、ほかのファイルへの参照は PNG 出力と同じく受け付けません。
- 画像生成モデルと、それを呼び出すコード。docsvg はモデルを呼び出さず、何も取得しません。

## レイアウトから条件画像を出す {#export}

```bash
docsvg condition export layout.svg --output cond \
  --select heading,product \
  --region price-space=640,470,220,140 \
  --protect price,logo \
  --size 1024x768
```

```text
wrote 3 region(s) at 1024 x 768 to cond
```

フォルダーには 5 つのファイルができます。

| ファイル | 内容 |
|---|---|
| `outline.png` | 8 ビットのグレー。選んだ要素と領域の輪郭が 255、それ以外が 0。 |
| `mask.png` | 8 ビットのグレー。選んだ要素か領域のどれかがある所が 255、それ以外が 0。 |
| `id-mask.png` | 8 ビットのグレー。背景が 0、それ以外はそのピクセルが属する領域の値。 |
| `foreground.png` | ストレートアルファの RGBA。`--protect` の要素だけを、ページと同じように描いたもの。 |
| `manifest.json` | サイズ、元の `viewBox` と SHA-256、crop、padding、fit、ページ座標とピクセルを行き来する行列、領域の対応表、保護した文字、警告。 |

`--select` には領域にする要素を id で指定します。値は指定した順に 1 から付きます。`--region name=x,y,width,height` は `viewBox` 単位の矩形を、そこに何が描かれていても一つの領域として加えます。まだ描かれていない価格の余白はこれで確保します。`--select` も `--region` もなければ、ページ全体が一つの領域です。

どの値が何を表すかは manifest の表にあります。

```json
"regions": [
  {"value": 1, "id": "heading", "kind": "element", "pixels": 36900, "visible_pixels": 36900, "bbox_pixels": [51, 51, 410, 90]},
  {"value": 2, "id": "product", "kind": "element", "pixels": 60289, "visible_pixels": 60289, "bbox_pixels": [371, 243, 282, 282]},
  {"value": 3, "id": "price-space", "kind": "rect", "rect": {"x": 640.0, "y": 470.0, "width": 220.0, "height": 140.0}, "pixels": 50478, "visible_pixels": 50478, "bbox_pixels": [691, 538, 282, 179]}
]
```

## ピクセルとページの対応 {#coordinates}

`page_to_pixel` は `[a, b, c, d, e, f]` で、SVG ルートのユーザー単位でのページ上の点 (x, y) はピクセル (a·x + c·y + e, b·x + d·y + f) に当たります。SVG の `matrix()` と同じ読み方です。`pixel_to_page` はその逆です。要素はどれも PNG 出力と同じレンダラーで、自身とグループの transform、clip、mask、opacity を付けて描くので、回転した要素、入れ子の要素、クリップされた要素も、描かれた場所にそのままマスクに入ります。

| オプション | 働き |
|---|---|
| `--size WxH` | 画像の大きさ（ピクセル）。一辺 8,192 まで。 |
| `--fit contain` | 既定。ページの縦横比を保って中央に置き、周りの帯は背景になります。 |
| `--fit cover` | ページで枠を埋め、はみ出した部分を切り落とします。 |
| `--fit stretch` | ページを枠に合わせて引き伸ばします。形がゆがみます。 |
| `--crop x,y,w,h` | ページのこの部分だけを、`viewBox` 単位で描きます。 |
| `--padding N` | ページか crop の四辺に `viewBox` 単位で N を足します。 |
| `--threshold N` | ピクセルを覆われているとみなす不透明度（1〜255、既定 128）。 |

`frame.content_pixels` は、ページの描いた部分が入る範囲です。その外のピクセルはどの画像でも背景なので、レターボックスの帯に余計なものが入ることはありません。

## マスクが表すもの、表さないもの {#semantics}

- 領域は、その要素がしきい値以上の不透明度で塗られている所です。透明な要素、図形の穴、画像の完全に透明な部分はマスクに入りません。何も覆わない要素には警告が出ます。
- 選ばなかった要素は、選んだ要素の上に塗られていても含めません。選んだ要素は矩形の後に、ページが塗る順に重ねます。重なった所は後の値が残り、各領域がどれだけ残ったかは `visible_pixels` でわかります。
- ID マスクの値は対応表の番号で、クラスのラベルではありません。独自のクラスや色パレットを求めるモデルには、そのアダプターが `id` をモデルの規約に変換して渡します。
- 奥行き、姿勢、法線は作りません。SVG の線からは得られないからです。

## 保護した文字とロゴを戻す {#composite}

```bash
docsvg condition composite generated.png --conditions cond --output final.png
```

`composite` は `--protect` の要素を、生成画像の解像度で SVG からもう一度描いて上に重ねます。価格もロゴも、どの大きさでも正確でくっきりしたままです。完全に不透明な保護ピクセルは生成画像のピクセルを置き換え、アンチエイリアスの縁は混ぜ合わせます。SVG は条件画像を作ったときと同じものでなければならず、SHA-256 を確かめます。ファイルを移したときは `--svg FILE` で場所を指定します。

条件画像と同じ縦横比の画像は、そのまま拡大縮小します。縦横比が違うときは、レイアウトをどう載せるかを指定します。

| `--fit` | 生成画像の上のレイアウト |
|---|---|
| `contain` | レターボックス。収まるように縮めて中央に置き、周りは生成画像のままです。 |
| `cover` | 切り抜き。覆うように拡大して中央に置き、はみ出した保護要素は切れて、警告に名前が出ます。 |
| `stretch` | 画像にぴったり合わせてゆがめます。 |

レポート（`--json`）には、使った行列、各保護要素の位置、切れたかどうか、保護要素が書く文字、`unresolved_fonts` と `unresolved_images` が入ります。指定のフォントで描けなかった文字と、ほかのファイルを指している、または復号できなかったために描かなかった画像です。`export` も同じものを `manifest.json` に書きます。

## 一つのレイアウトから複数のスタイル（Rust） {#providers}

Rust では、`document_svg::condition::provider` がモデルのアダプターが実装する契約です。アダプターが必要なものを宣言し、docsvg が境界で画像を変換して確かめ、`generate_candidates` がスタイルごとに一枚ずつ画像を頼んで、それぞれに合成します。

```rust
use document_svg::condition::provider::{
    ConditionKind, ConditionProvider, ProviderRequirements, StyleRequest, generate_candidates,
};
use document_svg::condition::{ConditionOptions, export};

struct MyModel;

impl ConditionProvider for MyModel {
    fn name(&self) -> &str { "my-model" }
    fn requirements(&self) -> ProviderRequirements {
        ProviderRequirements {
            conditions: vec![ConditionKind::Outline, ConditionKind::Mask],
            size_multiple: 64,
            ..ProviderRequirements::default()
        }
    }
    fn generate(&mut self, request: &StyleRequest<'_>) -> Result<image::RgbaImage, String> {
        // ここで request.style と request.conditions を使ってモデルを呼び出します。
        Ok(image::RgbaImage::new(request.width, request.height))
    }
}

let svg = std::fs::read("layout.svg")?;
let options = ConditionOptions {
    select: vec!["product".into()],
    protect: vec!["price".into(), "logo".into()],
    width: 1024,
    height: 768,
    ..ConditionOptions::default()
};
let set = export(&svg, &options, Some("layout.svg"))?;
let styles = ["warm studio light", "marble and gold", "forest morning"].map(String::from);
let candidates = generate_candidates(&svg, &set, &mut MyModel, &styles, None)?;
```

`ProviderRequirements` は、受け取る画像、サイズの倍数、ピクセル数の上限、各マスクのチャンネル（グレー、RGB、RGBA）とオン・オフの値、モデルが条件画像を拡大縮小する方法を宣言します。`prepare` と `validate` は、2 つの値以外を含むマスク（アンチエイリアスや混ぜ合わせた縁）、チャンネルの値の食い違い、透明なアルファ、どの領域にもない ID マスクの値、倍数でないサイズ、マスクを混ぜ合わせて拡大縮小するモデルを、ピクセルの位置と理由を添えて拒否します。API、認証情報、プロンプト、画像の保存先はアダプターの側が持ちます。実際の生成でモデルを比べるときは、構図への追従、保護した要素が残るか、人が候補を採用する割合、生成の費用を、別々の数字として測ってください。docsvg のレポートが扱うのは、保護した要素がどこに置かれたかだけです。

## AI エージェントから使う {#mcp}

`docsvg mcp` は同じオプションの `condition_export` と `condition_composite` を提供します。`condition_export` はフォルダーを書き、輪郭画像を画像として、manifest を JSON として返します。ほかのツールは [AI プロンプト向けの SVG](ai.md) を見てください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **条件画像は約束ではありません。** 生成画像が輪郭やマスクにどこまで従うかは、モデル、重み、設定によって違います。候補ごとにレイアウトを確かめてください。docsvg が保証するのは、条件画像と合成結果がページの示す位置にあることだけです。

> [!WARNING]
> **マスクの拡大縮小は最近傍だけにしてください。** マスクの縁を混ぜ合わせると内でも外でもない値ができ、2 つの領域の間の ID マスクの値はどちらも指しません。拡大縮小せずに、モデルが受け取るサイズで出力してください。

> [!WARNING]
> **フォントがないと保護した文字が変わります。** インストールされていないフォントの文字は代わりのフォントで描くか、まったく描かず、`unresolved_fonts` に載ります。合成結果に頼る前に、フォントを入れるか文字をパスに変換してください。

> [!WARNING]
> **選択は一意の id で行います。** `<defs>`、`<symbol>`、`<text>` の中の要素は単独では描かれないので拒否します。`<use>` か `<text>` 全体を選んでください。2 回使われている id も拒否します。

## 関連ページ {#related}

- [図面からロボット用の正解ラベル付き画像を作る](labelled-images.md): 学習用の場面、マスク、検品済みの画像。
- [AI プロンプト向けの SVG](ai.md): モデルが書いた SVG のための `check`、`render_svg` などのツール。
- [コマンドライン](cli.md): ほかのコマンドとオプションのすべて。
- [画像を SVG に](images.md): 逆向き、画像から SVG のパスへ。
- [Rust](rust.md): provider の契約が属するライブラリ。
