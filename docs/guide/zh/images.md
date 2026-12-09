# 图像转 SVG

docsvg 把 PNG、JPEG、BMP、GIF、WebP 和 TIFF 图像重新绘制为 SVG 路径，在任意缩放下都保持清晰。

它把图像分成几个灰度级，并用平滑曲线描摹每一级的轮廓。结果可以重新着色、作为形状编辑，而且对于线稿通常比原图更小。颜色不会保留。

![一张由 Codex 生成的插图，描摹为 8 个灰度级](https://ryusui-hiro.github.io/document-svg/assets/samples/raster-tones/page-0001.svg)

## 开始之前 {#before}

- 已安装 docsvg 或其中一个包。参见[安装](installation.md)。
- 一个图像文件。标志、扫描件和线稿的描摹效果最好。

## 描摹图像 {#trace}

<!-- tabs -->
### 命令行

```bash
docsvg sketch.png --output out/sketch
```

### Python

```python
from document_svg import convert
convert("sketch.png", "out/sketch", raster_tones=4)
```

### Node.js

```javascript
await convert('sketch.png', 'out/sketch', { rasterTones: 4 })
```
<!-- /tabs -->

黑白图像（只有两种颜色）会逐像素描摹为精确的矩形。其他所有图像都经过下面介绍的色调描摹器处理。

## 选择灰度级数 {#tones}

`--raster-tones N`（1 到 16，默认 8）设置图像保留多少个灰度级，包括黑色。

| 级数 | 适用于 | 典型大小 |
|---|---|---|
| `1` | 标志、签名、印章、扫描文字、线稿：在比中灰更暗的区域周围画一条黑色轮廓 | 最小 |
| `2`–`4` | 漫画、带少量平涂色调的图表、海报 | 小 |
| `8` | 插图、带阴影的绘图、文档照片 | 中 |
| `12`–`16` | 会出现色带的平滑阴影 | 最大 |

每一级是一个叠放的图层，因此文件大小大致随级数增长。

## 选择贴近原图的程度 {#fidelity}

`--raster-fidelity high` 保留每个细小斑点，并在更细的网格上以两倍以上的紧密度拟合轮廓。它与原图的接近程度约高 1–2 dB，文件约大三分之二。默认值 `standard` 会去掉小到看不见的斑点，更适合 Web。

```bash
docsvg scan.png --output out/scan --raster-tones 8 --raster-fidelity high
```

## 让文件更小 {#size}

级数多的描摹图像可能有数 MB 的路径数据。缩小它的三种方法，按效果从大到小排列：

1. 减少级数：用 `--raster-tones 4` 代替 8。
2. 压缩：`--svgz` 写出 `page-0001.svgz`，大小约为三分之一。当服务器以 `Content-Encoding: gzip` 发送 SVGZ 时，浏览器会显示它；`docsvg transform page-0001.svgz --output page-0001.svg` 可以恢复为普通 SVG。
3. 舍入：路径数据已经在四分之一像素的网格上使用整数，因此 `transform --precision` 在这里作用不大。

## 为描摹图像重新着色 {#recolour}

各图层是平涂的灰色，因此一条命令就能把描摹出的标志变成任意单一颜色：

```bash
docsvg logo.png --output out/logo --raster-tones 1
docsvg transform out/logo/page-0001.svg --output logo-brand.svg --monochrome "#3454d1" --responsive
```

## 已在内存中的图像（Rust） {#tiles}

Rust 函数 `vectorize::vectorize_tones_with_options` 无需文件即可描摹灰度像素，并提供另外四项控制：

| 选项 | 作用 |
|---|---|
| `thresholds: Some(vec![96.0, 160.0])` | 由你指定一级结束、下一级开始的灰度值，而不是根据图像拟合。所有必须一致的图像（或分块）请使用相同的值。 |
| `tile: Some(TraceTile::new(x, y, w, h))` | 描摹大图像中的一个分块。描摹器会读取分块周围的一圈边距，因此相邻分块能无缝衔接。 |
| `uniform_units: true` | 用同一网格、同一形式写出所有路径，使读取路径的程序永远不必处理两种坐标单位。 |
| `measure_accuracy: true` | 返回轮廓贴合图像的程度：绘制到错误灰度级的像素比例，以及每一级的重叠度（IoU）。 |

完整示例参见 [Rust](rust.md#vectorize)。

## 预期结果 {#expect}

- 轮廓是平滑曲线，而不是像素台阶，因此放大后边缘依然整洁。在 standard 精度下，非常细的噪点和半色调网点可能被合并或去掉。
- 彩色照片输出为灰度。对于必须完全一致的彩色图片，请保留原图；SVG 可以用 `<image>` 嵌入它。
- 转换报告把图层和路径计为节点。超出矢量预算的描摹会退回到更少的级数，并在警告中说明。

## 注意事项 {#pitfalls}

> [!WARNING]
> **颜色不会保留。** 彩色照片输出为灰度。当颜色很重要时，请保留原图；SVG 可以用 `<image>` 嵌入它。

> [!WARNING]
> **级数越多，文件越大。** 每一级是一个叠放的图层。首先减少级数或使用 `--svgz`，如[让文件更小](#size)所述。

> [!WARNING]
> **细节可能被合并或去掉。** 在 standard 精度下，非常细的噪点和半色调网点可能消失。要保留它们，请使用 `--raster-fidelity high`。

> [!WARNING]
> **描摹可能退回到更少的级数。** 超出矢量预算的描摹会使用更少的级数，并在警告中说明。

## 相关页面 {#related}

- [命令行](cli.md#transform): 为描摹得到的 SVG 重新着色、缩小和压缩。
- [Rust](rust.md#vectorize): 描摹已在内存中的灰度像素。
- [阅读转换报告](reports.md): 退回和其他警告出现在哪里。
- [示例](https://ryusui-hiro.github.io/document-svg/samples.html): 描摹图像与其他所有格式并列展示。
