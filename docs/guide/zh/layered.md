# 由图片生成分层素材

docsvg 把一张图片（例如模型生成的海报或图标）变成可编辑的分层素材：文字是文本，商品和装饰是透明图片或矢量部件，背景是单独的一层。可以对单个部件移动、隐藏、换色、改字，单独取出一个部件，并导出为 SVG、PNG 或 Office。

图层记录在 JSON 图层文档中。文档以哈希引用源图片，从不修改它。每个图层都写明来源：取自源文档自身的分组、由模型或规则推断、补绘生成，或是描摹而来。每次导出都会说明哪些图层仍是图片；只是把 PNG 嵌进 SVG 的素材，绝不会被称为"已矢量化"。

## 开始之前 {#before}

- 已安装 docsvg。见[安装](installation.md)。
- 一个来源：带有自身分组的 SVG 或文档，或者 PNG、JPEG 图片。
- 要把扁平图片拆成文字、背景和装饰图层，需要一个适配器：在 docsvg 之外运行的模型、抠图和背景补绘流程，由它写出图层文档。内置的 `fake` 适配器按颜色离线拆分，用于试用流程和测试。
- 编写或检查图层文档时使用的 schema：`docsvg layered schema` 会输出 `schemas/layer-asset-1.0.schema.json`。

## 修改一张促销图 {#quick}

仓库的测试素材（`tests/fixtures/layered/`）包含一个扁平图标和一张文字很少的促销图，各自附带一份手写的图层文档，代替适配器的输出：

```bash
docsvg layered validate promo.layers.json
docsvg layered preview promo.layers.json --output preview
docsvg layered edit promo.layers.json --output sale/sale.layers.json --text price="¥2,480" --recolor title=#ffd166
docsvg layered extract promo.layers.json --id badge --fit --output badge.svg --png badge.png
docsvg layered export promo.layers.json --output promo.pptx --json
```

`preview` 写出 `preview.png`：左边是源图片，右边是合成后的图层，都画在显示透明度的棋盘格上，并给出两者的相似度：

```text
wrote preview/preview.png (source | layers, 688 × 224)
promo.layers.json: looks like the source: pixels 1.000, structure 1.000, edges 1.000
promo.layers.json: stays a picture (not vectorized): background, product
promo.layers.json: note: 2 layer(s) stay pictures and are not vectorized: background, product
promo.layers.json: note: the layer structure was inferred by an adapter; it is not the designer's own layers
```

## 图层文档 {#format}

```json
{
  "layerAsset": "1.0",
  "canvas": {"width": 320, "height": 180},
  "source": {"href": "promo.png", "sha256": "…", "width": 320, "height": 180, "mediaType": "image/png", "kind": "flat-image"},
  "run": {"adapter": "my-pipeline", "model": "…", "modelVersion": "…", "date": "2026-12-12", "settings": {"seed": 7}},
  "structure": "inferred",
  "assets": {
    "background": {"kind": "raster", "href": "background.png", "role": "inpainted",
                   "generatedRegions": [{"x": 176, "y": 12, "width": 136, "height": 150}]},
    "product": {"kind": "raster", "href": "product.png", "role": "matte"},
    "badge": {"kind": "svg", "href": "badge.svg", "role": "generated"}
  },
  "layers": [
    {"id": "background", "kind": "image", "asset": "background"},
    {"id": "price", "kind": "text", "text": {"content": "¥1,980", "x": 20, "y": 84,
      "font": {"family": "Noto Sans SC, sans-serif", "size": 24}, "fill": "#ffd166",
      "recognition": {"confidence": 0.62, "alternatives": ["¥1.980"]}}},
    {"id": "product", "kind": "image", "asset": "product", "x": 210, "y": 30},
    {"id": "badge", "kind": "svg", "asset": "badge", "transform": [0.978, -0.208, 0.208, 0.978, 190.8, 20.4]},
    {"id": "cta", "kind": "group", "transform": [1, 0, 0, 1, 20, 118], "opacity": 0.95, "children": [
      {"id": "button", "kind": "path", "paths": [{"d": "M8 0H112…Z", "fill": "#ef476f"}]}
    ]}
  ],
  "inference": {"splits": [{"layers": ["product", "background"], "confidence": 0.7, "reason": "matted out, background painted in"}]}
}
```

| 部分 | 内容 |
|---|---|
| `canvas` | 以画布单位表示的尺寸；源为位图时，一个单位就是源图片的一个像素。 |
| `source` | 生成这些图层的图片：哈希、尺寸、类型，以及它是扁平图片还是带有自身结构。只读取，不写入。 |
| `run` | 适配器、模型、模型版本、日期和设置，便于复现和比较结果。 |
| `structure` | `source-derived`、`inferred`、`authored` 或 `flat`。 |
| `assets` | 按 ID 列出 RGBA 图片（`raster`，PNG 或 JPEG）和 SVG 片段（`svg`），每个都有角色：`source`、`matte`、`inpainted`、`generated`、`authored` 或 `derived`。补绘的背景是单独的素材，并列出补绘的区域。 |
| `layers` | 绘制顺序：第一个在最底层。每个图层有 ID 和 `kind`（`image`、`text`、`path`、`svg`、`group`），可选 `transform`（SVG 矩阵）、`opacity`、`visible`、`clip`（图层单位的路径数据）、`mask`（以其 alpha 或亮度决定图层显示多少的位图）和 `provenance`。 |
| `inference` | 适配器所做的拆分、其置信度和备注。 |

合成的 SVG 为每个图层生成一个带图层 ID 的 `<g>`，之后可以用动效或脚本找到它。SVG 片段内部的 ID 会加上图层 ID 前缀（`badge--glow`），因此两个使用相同 ID 的片段不会画出对方的渐变。

## 结构从何而来 {#structure}

以下三种能力分开处理，也分开标注：

| 能力 | 命令 | 结构 | 含义 |
|---|---|---|---|
| 取用源文档自身的分组 | `docsvg layered import logo.svg` 或 `deck.pptx` | `source-derived` | SVG 的每个元素成为一个图层；只负责放置内容（id、transform、opacity）的 `<g>` 成为图层组，给内容设置样式的 `<g>` 保持为一个部件。文档会先由转换器绘制，因此其分组是转换器对形状的绘制，而不是编辑应用自身的图层。 |
| 推断扁平图片的部件 | 适配器，或 `import poster.png --adapter fake` | `inferred` | 这是推测，绝不当作设计师的图层呈现。 |
| 把像素描摹成轮廓 | `edit --trace ID` | 图层来源变为 `traced` | 本库的位图描摹器沿着抠图的 alpha 描边。结果是近似的：柔和的边缘变成硬轮廓，各种颜色变成一个平均色。 |

不使用适配器时，PNG 或 JPEG 会作为一个图片图层导入（`flat`）。把扁平图片的结构称为 source-derived 的适配器输出会被拒绝。

## 检查 {#checks}

`docsvg layered validate` 为每个问题给出代码、JSON Pointer 和原因，有错误时以状态 1 退出。SVG 片段与 docsvg 读取的其他 SVG 走同一套检查，因此不会执行或获取任何东西：

| 代码 | 何时出现 |
|---|---|
| `malformed-xml` | 片段不是格式正确的 XML。 |
| `external-reference` | 素材路径是 URL、绝对路径或离开了文档所在文件夹，或者片段引用了自身之外的内容。不会获取任何东西。 |
| `svg-refused` | 片段含有脚本、外来内容、事件处理器、动画或实体声明。 |
| `undefined-asset` | 图层或蒙版引用了 `assets` 中没有的素材。 |
| `undefined-reference` | 片段使用了自身未定义的 `url(#id)` 或 `href="#id"`：部件必须自带所用的渐变和裁剪。 |
| `fragment-style` | 片段含有 `<style>` 样式表，合成后会改变其他所有图层的样式。 |
| `source-modified`、`source-hash` | 源文件本身的素材被赋予了其他角色，或者源图片不是生成这些图层的那一张。 |
| `asset-hash`、`asset-kind`、`asset-unreadable` | 素材与记录的哈希不符、类型不对或无法读取。 |
| `duplicate-id`、`invalid-id`、`kind-fields`、`invalid-number`、`invalid-color`、`invalid-path`、`undefined-layer`、`limit` | 文档本身的问题。 |

有错误的文档不会被合成、预览或导出。

## 编辑 {#edit}

编辑作用于副本，按顺序执行，要么全部生效，要么都不生效：

```bash
docsvg layered edit promo.layers.json --output sale/sale.layers.json \
  --text price="¥2,480" --recolor badge=#ef476f=#118ab2 --move product=-10,0 --hide cta
```

- `--move ID=DX,DY` 以父级单位移动图层。
- `--hide ID` 和 `--show ID`。
- `--recolor ID=TO` 或 `ID=FROM=TO` 修改文本、路径和 SVG 片段的颜色；对图片则修改该颜色的像素并保留其 alpha。修改后的图片或片段成为新素材（`badge.edited`，`derivedFrom: badge`），原素材保留给其他图层使用。
- `--text ID=TEXT` 替换文本图层的文字，并标记为已编辑。
- `--trace ID` 把图片图层的抠图描摹成路径图层。
- `--edits FILE.json` 以 JSON 读取同样的编辑：`[{"op": "replaceText", "id": "price", "text": "¥2,480"}]`。

`edit` 写出新文档，并把所需素材都复制到它旁边；内容不同的已有文件绝不覆盖。同样的编辑也可以在 `preview`、`extract` 和 `export` 中临时使用。

## 取出一个部件 {#extract}

`docsvg layered extract DOC --id ID --output part.svg` 把一个图层写成可独立绘制的 SVG：图层及其子图层，放在包含它的各级分组的变换、不透明度、裁剪和蒙版之内，嵌入所用的全部图片，并带上所用的渐变和裁剪。单独绘制的效果与在原位置完全相同。`--fit` 将其裁到部件范围；`--png` 同时绘制 PNG。

## 导出 {#export}

`docsvg layered export DOC --output FILE` 根据扩展名选择格式，绝不覆盖已有文件，并报告哪些仍是图片：

| 格式 | 文字 | 矢量部件 | 图片（RGBA、补绘的背景） |
|---|---|---|---|
| SVG | 保持为文本 | 路径和片段 | 嵌入的 PNG 或 JPEG：列在 `picture_layers` 中，绝不算作矢量化 |
| PNG | 像素 | 像素 | 像素：整个文件就是一张图片 |
| PPTX、DOCX、XLSX、draw.io | 经 `reverse --editable` 生成的文本框 | 绘制允许时为形状 | 图片对象 |
| PDF | 文本 | 矢量 | 图片 |

`--json` 给出每个图层的报告（`drawn_as`：`text`、`vector`、`picture` 或 `vector-with-pictures`）、`fully_vectorized`、`picture_layers`、Office 中文本框、形状和图片的统计，以及下面的审阅结果。Office 输出由合成的 SVG 重建，并不像源应用那样保存图层。

## 审阅 {#review}

`docsvg layered review DOC` 返回在信任这些图层之前，应用应该让人查看的内容：

- `low_confidence_text`：识别置信度低于阈值（`--threshold`，默认 0.8）的文字及其候选。
- `unresolved_fonts`：首选字体族未安装的文字，以及实际用来绘制的字体族。
- `inferred_layers` 和 `inferred_splits`：适配器拆分出的部件及其置信度。
- `generated`：模型补绘的素材及其区域。

同样的审阅结果也包含在 `validate --json`、`preview` 和每次导出的报告中。

## 适配器 {#adapters}

文字识别、抠图、背景补绘和候选选择都在 docsvg 之外、`LayerAdapter` 接口背后进行。核心会检查每个输出：`adapter::propose` 解析文档，从内存读取文件，像其他文档一样验证，确认它以哈希记录了所给的源图片，并拒绝把扁平图片的结构称为 source-derived 的输出。`RecordedAdapter` 回放保存的输出，例如为比较而保留的在线模型结果。

`FakeAdapter` 不需要模型：它按颜色把图片拆成 RGBA 抠图，逐行补出其下方的背景（记录为补绘区域），把每个部件标为带置信度的推断，不读取文字。

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg layered preview poster/layers.json --output poster/preview
```

## 评估模型 {#evaluate}

`docsvg layered evaluate` 分别给出四项指标，从不合并为一项：

| 指标 | 方法 | 所需 |
|---|---|---|
| 视觉一致 | 合成图层与源图片在像素、结构和边缘上的相似度 | 源图片 |
| 图层分离 | 对参考分解中的每个图层，取候选图层中不透明像素交并比最高的一个 | `--reference` |
| 文字准确度 | 对参考中的每个文本图层，取 1 减去编辑距离除以期望长度 | `--reference` |
| 编辑时间 | 人修正结果所用的秒数，由宿主测量 | `--editing-seconds` |

测试和 CI 只使用测试素材和 fake 适配器，不需要付费 API、网络或下载模型。在线模型的比较是可选的，在 CI 之外进行：

1. 在 docsvg 之外用同一批图片运行每个模型，把每个输出保存为图层文档，并在 `run` 中写明适配器、`model`、`modelVersion`、`date` 和 `settings`。
2. 为每张图片手写一份参考分解。
3. 对每个输出运行 `docsvg layered validate`，连同代码保留失败记录：失败也是结果。
4. 在有人用你的应用修正并计时之后，对每个输出运行 `docsvg layered evaluate answer/layers.json --reference reference.layers.json --editing-seconds 95 --output record.json`。
5. 把记录与图片放在一起保存。每项指标单独报告；测量之前不要假设模型能达到的数值。

## 限制 {#limits}

文档最多 4 MiB，图层最多 1,000 个、最多嵌套 16 层，单个素材最多 32 MiB、合计 128 MiB，画布每边最多 16,384 单位，绘制最多 4,000 万像素，文字最多 10,000 个字符。fake 适配器最多读取 400 万像素。在 Rust 中用 `Limits` 设置。

## 从 Rust 和 MCP 使用 {#api}

```rust
use document_svg::layered::{self, Edit, LayeredAsset, Limits};

let limits = Limits::default();
let asset = LayeredAsset::open(std::path::Path::new("promo.layers.json"), &limits)?;
assert!(asset.validate(&limits).ok());
let (edited, notes) = layered::apply(&asset, &[Edit::ReplaceText { id: "price".into(), text: "¥2,480".into() }], &limits)?;
let composition = layered::compose(&edited, &limits)?;          // .svg, .picture_layers, .fully_vectorized
let part = layered::extract(&edited, "badge", true, &limits)?;  // 可独立绘制的 SVG
let report = layered::export(&edited, std::path::Path::new("promo.pptx"), None, 1.0, &limits)?;
let review = layered::review(&edited, layered::DEFAULT_REVIEW_THRESHOLD);
```

通过 MCP，`layered_asset` 工具接受 `action`（`validate`、`review`、`preview`、`extract` 或 `export`）、以 `path` 或 `document` 给出的文档，以及 `edits`。预览以图片返回，取出的部件和 SVG 以文本返回；Office、PDF 等文件只会写到服务器文件夹内的新 `output`。

## 常见问题 {#pitfalls}

> [!WARNING]
> **推断的不是设计师的图层。** 模型给出的图层是对扁平图片部件的推测。请把 `review` 给人看，不要把推断的结构当作原文件的图层。

> [!WARNING]
> **SVG 中的图片仍是图片。** 放进 SVG 或 PPTX 的 RGBA 抠图和补绘背景仍是像素。请查看 `picture_layers`，只有在近似轮廓足够时才描摹部件。

> [!WARNING]
> **字体取决于绘制环境。** 文字用绘制环境中安装的字体绘制。请查看 `unresolved_fonts`，比较图片前先安装字体（中文可用 Noto Sans CJK）。

> [!WARNING]
> **补绘的像素是编造的。** 补绘的背景是模型对部件背后内容的猜测，位置写在 `generatedRegions` 中。

## 相关页面 {#related}

- [只重画漏掉的线](redraw.md)：把成品照片与计划比较。
- [SVG 素材动效](motion.md)：按图层 ID 让部件动起来。
- [图像转 SVG](images.md)：用位图描摹器把图片转成 SVG。
- [PDF 与 Office 文档](office.md)：`reverse --editable` 在 PPTX、DOCX 和 XLSX 中重建的内容。
- [用于 AI 提示词的 SVG](ai.md)：检查和绘制模型写出的 SVG。
