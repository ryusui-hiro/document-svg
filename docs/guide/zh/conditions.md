# 把版式用作图像生成的条件

`docsvg condition` 把 SVG 版式转换成图像生成模型作为空间条件接收的图像，并把准确的文字和标志放回模型画出的图像上。

先用 SVG 排好页面：商品居中，标题在左上，右下留出放价格的空白。`condition export` 把选中的元素画成轮廓图、二值蒙版和每个元素或命名矩形各有一个值的 ID 蒙版，把受保护的文字和标志画成前景图层，并在 `manifest.json` 中记录每个像素对应页面的哪个位置。用任意模型生成几种背景后，`condition composite` 会按各自的分辨率把受保护的前景叠上去。

## 开始之前 {#before}

- `docsvg` 在 `PATH` 中。参见[安装](installation.md#cli)。
- 一个静态 SVG 页面，其中的部件带有 `id`：商品、标题、价格、标志等。与 PNG 输出一样，脚本、动画和指向其他文件的引用会被拒绝。
- 一个图像生成模型以及调用它的代码。docsvg 不调用任何模型，也不获取任何内容。

## 从版式导出条件图像 {#export}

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

文件夹中有五个文件：

| 文件 | 内容 |
|---|---|
| `outline.png` | 8 位灰度：选中元素和区域的边缘为 255，其他为 0。 |
| `mask.png` | 8 位灰度：有任一选中元素或区域的地方为 255，其他为 0。 |
| `id-mask.png` | 8 位灰度：背景为 0，其他为该像素所属区域的值。 |
| `foreground.png` | 直通 alpha 的 RGBA：只有 `--protect` 的元素，按页面上的样子绘制。 |
| `manifest.json` | 尺寸、源 `viewBox` 和 SHA-256、裁剪、留白、fit、页面坐标与像素之间的矩阵、区域对照表、受保护的文字和警告。 |

`--select` 按 id 指定成为区域的元素，值按给出的顺序从 1 开始。`--region name=x,y,width,height` 以 `viewBox` 单位添加一个矩形，无论那里画了什么都算作一个区域，用来为尚未画出的价格留出位置。既没有 `--select` 也没有 `--region` 时，整页是一个区域。

manifest 中的表说明每个值代表什么：

```json
"regions": [
  {"value": 1, "id": "heading", "kind": "element", "pixels": 36900, "visible_pixels": 36900, "bbox_pixels": [51, 51, 410, 90]},
  {"value": 2, "id": "product", "kind": "element", "pixels": 60289, "visible_pixels": 60289, "bbox_pixels": [371, 243, 282, 282]},
  {"value": 3, "id": "price-space", "kind": "rect", "rect": {"x": 640.0, "y": 470.0, "width": 220.0, "height": 140.0}, "pixels": 50478, "visible_pixels": 50478, "bbox_pixels": [691, 538, 282, 179]}
]
```

## 像素与页面的对应 {#coordinates}

`page_to_pixel` 是 `[a, b, c, d, e, f]`：以 SVG 根元素用户单位表示的页面点 (x, y) 落在像素 (a·x + c·y + e, b·x + d·y + f)，读法与 SVG 的 `matrix()` 相同。`pixel_to_page` 是反向变换。每个元素都由与 PNG 输出相同的渲染器绘制，并带上自身和所在组的 transform、clip、mask 和 opacity，因此旋转、嵌套或被裁剪的元素在蒙版中的位置就是它被画出的位置。

| 选项 | 作用 |
|---|---|
| `--size WxH` | 图像尺寸（像素），每边最多 8,192。 |
| `--fit contain` | 默认。保持页面比例并居中，周围的边条是背景。 |
| `--fit cover` | 页面填满画框，超出的部分被裁掉。 |
| `--fit stretch` | 把页面拉伸到画框，会变形。 |
| `--crop x,y,w,h` | 只绘制页面的这一部分，以 `viewBox` 单位表示。 |
| `--padding N` | 在页面或裁剪区域四周各加 N 个 `viewBox` 单位。 |
| `--threshold N` | 像素被视为覆盖的不透明度（1 到 255，默认 128）。 |

`frame.content_pixels` 是页面被绘制部分所在的范围。范围外的像素在每张图中都是背景，所以信箱边条里不会出现多余内容。

## 蒙版表示什么、不表示什么 {#semantics}

- 区域是该元素以不低于阈值的不透明度绘制的地方。透明的元素、图形中的洞以及图片完全透明的部分都不在蒙版中。什么也没覆盖的元素会得到一条警告。
- 未选中的元素不计入，即使它画在选中元素之上。选中的元素在矩形之后按页面的绘制顺序叠放；重叠处保留后面的值，`visible_pixels` 说明每个区域还剩多少。
- ID 蒙版的值是对照表中的序号，不是类别标签。需要自己的类别或调色板的模型，由其适配器把 `id` 转换成模型的约定。
- 不生成深度、姿态或法线：SVG 的线条中没有这些信息。

## 放回受保护的文字和标志 {#composite}

```bash
docsvg condition composite generated.png --conditions cond --output final.png
```

`composite` 按生成图像的分辨率从 SVG 重新绘制 `--protect` 的元素并叠在上面，因此价格和标志在任何尺寸下都准确清晰。完全不透明的受保护像素替换生成的像素，抗锯齿边缘则混合。SVG 必须是导出条件图像时所用的那个：会检查它的 SHA-256。文件移动过时，用 `--svg FILE` 给出路径。

与条件图像比例相同的图像直接缩放。比例不同时，需指定版式如何放在图上：

| `--fit` | 版式在生成图像上的位置 |
|---|---|
| `contain` | 信箱：缩放到能放下并居中，周围保留生成的像素。 |
| `cover` | 裁剪：缩放到覆盖并居中，落在外面的受保护元素被裁掉，并在警告中列出名称。 |
| `stretch` | 变形以正好填满图像。 |

报告（`--json`）给出所用的矩阵、每个受保护元素的位置、是否被裁掉、受保护元素写的文字，以及 `unresolved_fonts` 和 `unresolved_images`：没有用所要求的字体绘制的文字，以及因为指向其他文件或无法解码而未绘制的图片。`export` 也把同样的内容写入 `manifest.json`。

## 一个版式生成多种风格（Rust） {#providers}

在 Rust 中，`document_svg::condition::provider` 是模型适配器要实现的约定。适配器声明它需要什么，docsvg 在边界上转换并检查图像，`generate_candidates` 为每种风格请求一张图并分别合成：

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
        // 在这里用 request.style 和 request.conditions 调用模型。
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

`ProviderRequirements` 声明要接收的图像、尺寸倍数、像素上限、每种蒙版的通道（灰度、RGB 或 RGBA）及其开、关两个值，以及模型缩放条件图像的方式。`prepare` 和 `validate` 会拒绝以下情况，并给出像素位置和原因：蒙版含有两个值以外的值（抗锯齿或混合过的边缘）、各通道的值不一致、alpha 透明、ID 蒙版中有任何区域都没有的值、尺寸不是倍数，以及会以混合方式缩放蒙版的模型。API、凭据、提示词和图像的保存位置都由适配器负责。在真实生成中比较模型时，请把对版式的遵循程度、受保护元素是否保留、人们采用其候选图的比例以及生成费用作为四个独立的数字来衡量；docsvg 的报告只涉及受保护元素被放到了哪里。

## 在 AI 智能体中使用 {#mcp}

`docsvg mcp` 提供选项相同的 `condition_export` 和 `condition_composite`。`condition_export` 写出文件夹，并把轮廓图作为图像、把 manifest 作为 JSON 返回。其他工具参见[用于 AI 提示词的 SVG](ai.md)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **条件图像不是承诺。** 生成图像在多大程度上遵循轮廓和蒙版，取决于模型、权重和设置。请检查每个候选图的版式；docsvg 只保证条件图像和合成结果位于页面所示的位置。

> [!WARNING]
> **只用最近邻方式缩放蒙版。** 混合蒙版边缘会产生既不在内也不在外的值，两个区域之间的 ID 蒙版值不代表任何一个。请按模型接收的尺寸导出，而不要缩放。

> [!WARNING]
> **缺少字体会改变受保护的文字。** 字体未安装的文字会用替代字体绘制，或者根本不绘制，并列在 `unresolved_fonts` 中。依赖合成结果之前，请安装字体或把文字转换为路径。

> [!WARNING]
> **按唯一的 id 选择。** `<defs>`、`<symbol>` 或 `<text>` 内部的元素不会单独绘制，因此会被拒绝；请选择 `<use>` 或整个 `<text>`。使用了两次的 id 也会被拒绝。

## 相关页面 {#related}

- [从图纸制作机器人用的带标签图像](labelled-images.md)：用于训练的场景、掩码和经过检查的图像。
- [用于 AI 提示词的 SVG](ai.md)：针对模型所写 SVG 的 `check`、`render_svg` 等工具。
- [命令行](cli.md)：其他所有命令和选项。
- [图像转 SVG](images.md)：反方向，从图像到 SVG 路径。
- [Rust](rust.md)：provider 约定所属的库。
