# 文档列表的缩略图

文档的列表或网格如果为每个文档配上第一页的图片，会更好看。本示例以 SVG 生成这些缩略图，同时给出每张缩略图在屏幕上所占的尺寸，因此列表可以在任何图像加载之前完成布局，图像陆续到达时也不会跳动。

## 脚本 {#code}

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

- `width_points` 和 `height_points` 是第一页以点为单位的尺寸。这里只有它们的比例有意义：它把 160 像素的固定宽度换算为合适的高度，无论是纵向页面、横向工作表还是 16:9 的幻灯片。
- `transform()` 让缩略图变得更小：没有空白，坐标保留一位小数，没有元数据。缩略图不需要更多。
- 保留 `version`，以便在升级 document-svg 时重新生成缩略图。

## 得到的结果 {#output}

对于一个包含 Word 文件、US Letter 尺寸 PDF、演示文稿和横向工作簿的文件夹，`thumbs/index.json` 是：

```json
{
  "sample.docx": {"width": 160, "height": 226, "pages": 2, "version": "2.1.0"},
  "sample.pdf":  {"width": 160, "height": 207, "pages": 2, "version": "2.1.0"},
  "sample.pptx": {"width": 160, "height": 90,  "pages": 2, "version": "2.1.0"},
  "sample.xlsx": {"width": 160, "height": 113, "pages": 4, "version": "2.1.0"}
}
```

`transform()` 把这些第一页从 30.9、13.7、4.3 和 97.5 KB 缩小到 25.2、12.2、3.5 和 78.6 KB。

## 列表布局 {#layout}

为每个 `<img>` 设置其 `width` 和 `height`。浏览器会立即预留这块空间，而带有 `viewBox` 的 SVG 会缩放以填满它：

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

对于由等大单元格组成的网格，请改为把图像放进固定大小的框中，让它在框内适配：

```css
.documents img { width: 160px; height: 226px; object-fit: contain; background: #f4f4f5; }
```

在 React 或其他框架中，传入同样的数字：`<img src={url} width={thumb.width} height={thumb.height} alt="" loading="lazy" />`。如果 SVG 文本来自 API 而不是 URL，请像[在网页中显示页面](web.md#server)中那样通过 Blob URL 显示它。

## 常见陷阱 {#pitfalls}

- **`max_pages=1` 并不表示“只取第一页”。** 它是一个安全上限，页数更多的文档会失败：`safety limit exceeded: PDF contains 2 pages; maximum is 1`。请把它设为你接受的最长文档的页数，并使用 `pages[0]`。
- **整个文档都会被转换。** 没有只转换第 1 页的选项，因此 300 页 PDF 的一张缩略图需要一次完整的转换。请在文档到达时生成一次缩略图并保存下来。如果你已经在[任务队列](recipe-queue.md)中转换文档，请使用它的 `page-0001.svg` 和其 `conversion.json` 中的页面尺寸，而不是再转换一次。
- **点不是像素。** 1 点是 1/72 英寸，1 个 CSS 像素是 1/96 英寸，因此 612 点宽的页面在原尺寸下是 816 像素宽。请像上面那样使用比例，而不是这些数字本身。
- **内容复杂的页面依然复杂。** 缩略图 SVG 仍然包含页面上的每一条线，因此一个密集的电子表格页面仍有数十 KB。如果你需要固定尺寸的小文件，请用 `reverse(svg_path, "thumb.png")` 渲染 PNG。它以每英寸 96 像素按原尺寸渲染页面（横向 A4 页面为 1123 × 794），因此之后请用图像库把 PNG 缩小。
- **使用 `loading="lazy"`。** 这样，一个包含一百个文档的列表只会获取屏幕上的缩略图。
