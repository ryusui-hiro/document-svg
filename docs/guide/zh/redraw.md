# 只重画漏掉的线

`docsvg redraw` 把图画、绘图机和照片连成一个闭环。它从分层图像中取出线条，把成品照片叠放到计划上，用照片自身的像素核对模型所说的缺失，并生成一份只重画这些线的[作业记录](work-plans.md)。

以前漏画一笔，要么整张重画，要么手工挑出操作。docsvg 不调用模型，也不驱动机器。

## 开始之前 {#before}

- 一台经过校准的绘图机及其配置文件。参见[作业计划](work-plans.md)。
- 一台相机，以及工作面上四个以上位置已知的标记。有第五个标记，才能发现测量错误。

## 取出线条 {#lines}

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg redraw lines poster/layers.json --output lines.svg
```

只保留矢量图层。图片没有线条，文字需要先转成轮廓，带裁剪或蒙版的图层会画出边界；这些都会连同原因列为已排除。填充图形只画轮廓。本来就只有线条的 SVG 不需要 `redraw lines`。

然后制定作业计划并绘制：

```bash
docsvg work plan lines.svg --job job.json --profile plotter.json --output plan.json
docsvg work gcode plan.json --profile plotter.json --svg lines.svg --run run.json --output plan.nc
```

画完后，用 `docsvg work reconcile` 根据机器日志确定结果。在作业中写上 `capture`，最后就会拍照。

## 把照片叠放到计划上 {#photo}

```json
{"schema": "document-svg/redraw-photo", "schema_version": "1.0", "file": "sheet.jpg",
 "marks": [{"surface": [10, 10], "pixel": [212, 188]},
           {"surface": [410, 10], "pixel": [3810, 240]},
           {"surface": [410, 287], "pixel": [3702, 2760]},
           {"surface": [10, 287], "pixel": [190, 2690]},
           {"surface": [210, 150], "pixel": [2004, 1462]}],
 "max_residual": 4, "tolerance": 1}
```

```bash
docsvg redraw context plan.json --photo photo.json --output look
```

`surface` 是标记在作业工作面上的位置，使用相同的单位和坐标轴；`pixel` 是它在照片中的位置。相机可以斜着拍。偏差超过 `max_residual` 像素的标记会被拒绝。`tolerance` 是线条允许偏离计划位置的距离，使用工作面的单位。

文件夹中有校正为正上方视角的 `photo.png`、大小和位置相同的 `plan.png`，以及 `context.json`。把三者都交给模型。模型以 `element_id` 回答缺失或过淡的线，并列出多余的笔迹。

## 判定并重画 {#judge}

```bash
docsvg redraw judge plan.json --photo photo.json --answer answer.json \
  --run run.json --output again
docsvg work gcode plan.json --profile plotter.json --svg lines.svg \
  --run again/run.json --output again.nc
```

```text
svg-poly-3: to be drawn again
svg-poly-2: not taken: the photograph shows it
1 line(s) to draw again
```

docsvg 沿着模型所指的线查看照片，把颜色与周围的纸比较。有其他线经过的地方不计入。

| 判定 | 含义 |
|---|---|
| `supported` | 不到一半的线有墨迹，或墨迹比其他线淡得多。将重画 |
| `refuted` | 照片中能看到这条线 |
| `cannot_tell` | 线在照片中露出的部分太少，或离其他线太近 |

具体数值在 `redraw.json` 中。照片中缺失而模型没有指出的线只列在 `not_claimed` 中，不会重画，请亲自查看。多余的笔迹也会判定，但笔无法把它们擦掉。用 `--trace` 提供该次运行的[固件跟踪](firmware-trace.md)索引，每条要重画的线就会附上当时的记录。没有要重画的线时，退出码为 1。

## 在 Rust 中使用 {#api}

```rust
use document_svg::redraw::{judge, rectify};

let sheet = rectify(&plan, &photo, &photograph)?;
let (report, run) = judge(&plan, &sheet, &answer, Some(&previous))?;
```

没有 MCP 工具。`docsvg redraw schema answer|photo|report` 可输出 JSON Schema。

## 尚未验证 {#unverified}

以上用测试生成的照片（斜拍、光线不均）和编造的回答测试过，没有使用真实的机器、相机或模型。

- 在真实的光线、纸张和笔下能分辨到什么程度。
- 模型能多准确地发现漏画。

## 注意事项 {#pitfalls}

> [!WARNING]
> **重画之前不要移动纸张。** 纸相对机器移动了，docsvg 无从得知，线会画在旧线旁边。

> [!WARNING]
> **颜色浅的笔可能被判为缺失。** 墨迹必须能与纸区分开。请在均匀、无阴影的光线下拍照，重画之前先查看数值。

> [!WARNING]
> **运行之前请检查 G-code。** 机器的行程会按配置文件核对，但不知道台面上放了什么。

## 相关页面 {#related}

- [作业计划](work-plans.md)：计划、模拟和继续绘制。
- [由图片生成分层素材](layered.md)：把一张图分成图层。
- [图纸元素与固件跟踪](firmware-trace.md)：画某条线时机器做了什么。
