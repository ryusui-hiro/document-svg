# 从图纸制作机器人用的带标签图像

`docsvg labelled` 把托盘、货架或工作单元的图纸变成带标签的训练图像。它每次只改变布局中的一处，并为每个场景绘制掩码。图像由你自己的图像模型生成，再由模型或人检查，只有合格的才进入数据集。

给照片加标签很费时，零件放错位置之类的少见情形也几乎收集不到。生成的图像不一定符合要求，一旦不符，标签就是错的。docsvg 不调用模型，也不做训练。

## 开始之前 {#before}

- 一个静态 SVG，其中每个要加标签的物体都带有 `id`。其他格式的图纸请先[转换](cli.md)，并为元素加上 id。
- 你自己的图像模型，能以掩码或轮廓为条件。参见[空间条件](conditions.md)。

## 制作场景 {#scenes}

```json
{"schema": "document-svg/labelled-plan", "schema_version": "1.0",
 "drawing": {"path": "tray.svg", "revision": "B"}, "width": 1024, "height": 768,
 "regions": [{"id": "bracket", "name": "钢制支架"},
             {"id": "spacer", "name": "蓝色圆形垫片"}],
 "protect": ["label"],
 "vary": {"swap": ["bracket", "spacer"], "remove": ["spacer"]},
 "scenes": [{"id": "blocked", "changes": [
   {"do": "add", "id": "box", "name": "纸箱", "rect": [100, 85, 30, 20]}]}]}
```

```bash
docsvg labelled scenes plan.json --output scenes
```

| 键 | 生成的场景 |
|---|---|
| `vary.swap` | 所列物体每两个互换位置，各成一个场景 |
| `vary.remove` | 所列物体逐个去掉，各成一个场景 |
| `scenes` | 用 `move`、`swap`、`remove`、`add` 自行组合的场景 |

原图纸成为场景 `base`。每个场景有一个文件夹，内含 `layout.svg`、`outline.png`、`mask.png`、`id-mask.png` 和 `manifest.json`。同一个掩码值在所有场景中都代表同一物体。长度使用图纸的单位。

## 准备图像 {#prepare}

用你的模型按场景生成图像，然后写明每张图像属于哪个场景：

```json
{"schema": "document-svg/labelled-images", "schema_version": "1.0",
 "images": [{"id": "0001", "file": "0001.png", "scene": "swap-bracket-spacer",
   "generator": {"provider": "…", "model": "…", "seed": "7", "terms": "…"}}]}
```

```bash
docsvg labelled prepare scenes --images images.json --output pictures
```

docsvg 把 `protect` 中的元素重新叠加到图像上，使文字和标签准确无误，并把掩码缩放到图像大小。宽高比与场景不同的图像，或重复使用的图像，会列入 `unusable`。`contexts/0001.json` 告诉检查者每个区域应该出现什么。

## 检查图像 {#inspect}

把图像和它的 context 交给模型，并以 `answer_schema` 作为结构化输出。模型对每个区域回答 `match`、`wrong`、`missing` 或 `unclear`，并在 `extras` 中列出没有要求的物体。人也用同样的格式回答，写上 `"inspector": "person"`。

```bash
docsvg labelled collect pictures --answers answers/*.json --output dataset
```

只有所有检查都全部为 `match` 且 `extras` 为空的图像才会入选。没有人检查过的图像不会入选。`dataset.json` 为每张图像记录图纸及其版本、改动之处、条件图像的哈希、生成模型及其 seed 和条款，以及检查者。不合格的图像连同原因一起列出。

## 衡量检查者 {#agreement}

让人也检查其中一部分图像，挑选时不要看模型的判断：

```bash
docsvg labelled agreement pictures --answers answers/*.json people/*.json
```

```json
{"model": "gpt-6.3-astra", "regions": {"compared": 600, "agreed": 571,
 "passed_wrongly": 9, "refused_wrongly": 20, "rate": 0.9517}}
```

最需要关注的是 `passed_wrongly`：人判为不合格而模型放行的数量，也就是混入数据集的错误标签。

## 在 Rust 中使用 {#api}

```rust
use document_svg::labelled::{collect, scenes};

let set = scenes(&plan, &plan_sha256, &drawing, |made| save(made))?;
let dataset = collect(&pictures, &pictures_sha256, &answers)?;
```

没有 MCP 工具。`docsvg labelled schema 名称` 可输出 JSON Schema。

## 尚未验证 {#unverified}

以上用编造的托盘、测试中绘制的图像和编造的检查结果测试过，没有使用图像模型或检查模型。

- 图像模型在多大程度上遵守掩码。
- 模型检查得有多准。依赖它之前，请先用 `agreement` 测量。
- 用这样的图像训练，机器人是否识别得更好。

## 注意事项 {#pitfalls}

> [!WARNING]
> **掩码表示的是图纸的内容，不是图像中实际的样子。** 物体偏差几个像素仍会通过检查。需要精确边缘时，请先核对掩码。

> [!WARNING]
> **请确认图像模型的条款。** 有些条款禁止用生成的图像做训练。没有写 `terms` 的图像会列在 `without_terms` 中。

> [!WARNING]
> **不检查改动后的布局是否可能出现。** 零件可能重叠或悬空。这些场景用于识别物体，不能用于规划动作。

## 相关页面 {#related}

- [空间条件](conditions.md)：轮廓、掩码和受保护的前景。
- [反例场景](counterexample.md)：改变场景，找出控制失败之处。
- [模型比较](model-comparison.md)：比较多个模型对同一文档的说法。
