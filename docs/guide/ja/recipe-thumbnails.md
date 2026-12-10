# 文書一覧のサムネイル

文書の一覧やグリッドは、それぞれの最初のページの画像があると見栄えがよくなります。このレシピでは、そのサムネイルを SVG として、それぞれが画面上で占めるサイズと一緒に作ります。そのため、画像が 1 枚も読み込まれないうちに一覧をレイアウトでき、画像が届く間にレイアウトがずれることもありません。

## スクリプト {#code}

```bash
python -m pip install document-svg
```

```python
# thumbnails.py — first-page thumbnails and their sizes for a document list
import json
from pathlib import Path

from document_svg import preview, transform

THUMB_WIDTH = 160    # CSS pixels in the list


def thumbnail(path: Path) -> dict:
    # max_pages is a ceiling, not "first N pages": a longer document is rejected,
    # so set it to the longest document you accept and keep page 1.
    result = preview(path, max_pages=500, max_total_svg_bytes=128 * 1024 * 1024, jobs=4)
    first = result["pages"][0]
    svg = transform(first["svg"], minify=True, precision=1, remove_metadata=True)
    return {
        "svg": svg,
        "width": THUMB_WIDTH,
        "height": round(THUMB_WIDTH * first["height_points"] / first["width_points"]),
        "pages": result["page_count"],
        "version": result["version"],
    }


out = Path("thumbs")
out.mkdir(exist_ok=True)
index = {}
for path in sorted(Path("documents").iterdir()):
    thumb = thumbnail(path)
    (out / f"{path.name}.svg").write_text(thumb.pop("svg"), encoding="utf-8")
    index[path.name] = thumb
(out / "index.json").write_text(json.dumps(index, indent=2), encoding="utf-8")
print(json.dumps(index, indent=2))
```

- `width_points` と `height_points` は、最初のページのサイズをポイントで表したものです。ここで意味があるのはその比率だけです。比率を使えば、160 ピクセルの固定の幅から、縦向きのページ、横向きのシート、16:9 のスライドそれぞれに合う高さが求まります。
- `transform()` はサムネイルを小さくします。空白をなくし、座標を小数点以下 1 桁にし、メタデータを取り除きます。サムネイルにそれ以上は要りません。
- `version` を残しておくので、document-svg をアップグレードしたときにサムネイルを作り直せます。

## 得られるもの {#output}

Word ファイル、US Letter の PDF、スライドのデッキ、横向きのブックが入ったフォルダでは、`thumbs/index.json` は次のようになります。

```json
{
  "sample.docx": {"width": 160, "height": 226, "pages": 2, "version": "2.1.0"},
  "sample.pdf":  {"width": 160, "height": 207, "pages": 2, "version": "2.1.0"},
  "sample.pptx": {"width": 160, "height": 90,  "pages": 2, "version": "2.1.0"},
  "sample.xlsx": {"width": 160, "height": 113, "pages": 4, "version": "2.1.0"}
}
```

`transform()` によって、最初のページは 30.9、13.7、4.3、97.5 KB から 25.2、12.2、3.5、78.6 KB になりました。

## 一覧をレイアウトする {#layout}

すべての `<img>` に `width` と `height` を指定します。ブラウザはその場所をすぐに確保し、`viewBox` を持つ SVG はそれを埋めるように拡大縮小されます。

```html
<!-- list.html, a Jinja template; thumbs is the dict from index.json -->
<ul class="documents">
  {% for name, thumb in thumbs.items() %}
  <li>
    <img src="/thumbs/{{ name }}.svg" width="{{ thumb.width }}" height="{{ thumb.height }}"
         alt="" loading="lazy" decoding="async">
    <span>{{ name }} · {{ thumb.pages }} pages</span>
  </li>
  {% endfor %}
</ul>
```

同じ大きさのセルが並ぶグリッドでは、代わりに画像を固定サイズの箱に入れ、その中に収まるようにします。

```css
.documents img { width: 160px; height: 226px; object-fit: contain; background: #f4f4f5; }
```

React などのフレームワークでも、同じ数値を渡します。`<img src={url} width={thumb.width} height={thumb.height} alt="" loading="lazy" />` のようにします。SVG のテキストが URL ではなく API から届く場合は、[Web ページにページを表示する](web.md#server)のように Blob URL を通して表示してください。

## 落とし穴 {#pitfalls}

- **`max_pages=1` は「最初のページだけ」という意味ではありません。** これは安全のための上限で、それより多くのページを持つ文書は `safety limit exceeded: PDF contains 2 pages; maximum is 1` で失敗します。受け付ける最も長い文書に合わせて設定し、`pages[0]` を使ってください。
- **文書全体が変換されます。** 1 ページ目だけを変換するオプションはないので、300 ページの PDF のサムネイルには、まるごと 1 回分の変換がかかります。サムネイルは文書が届いたときに一度だけ作り、保存しておいてください。すでに[ジョブキュー](recipe-queue.md)で文書を変換している場合は、もう一度変換する代わりに、その `page-0001.svg` と、その `conversion.json` にあるページのサイズを使ってください。
- **ポイントはピクセルではありません。** 1 ポイントは 1/72 インチ、CSS の 1 ピクセルは 1/96 インチなので、幅 612 ポイントのページは、原寸で幅 816 ピクセルになります。数値そのものではなく、上のように比率を使ってください。
- **細かいページは細かいままです。** サムネイルの SVG にもページのすべての線が残るので、密な表計算のページは数十 KB のままです。決まったサイズの小さなファイルが必要なら、`reverse(svg_path, "thumb.png")` で PNG を描画してください。ページは 96 ピクセル/インチの原寸で描画されるので（横向きの A4 のページなら 1123 × 794）、そのあと画像ライブラリで PNG を縮小してください。
- **`loading="lazy"` を使ってください。** そうすると、100 件の文書の一覧でも、画面に見えているサムネイルだけを取得します。
