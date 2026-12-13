# 把会议录像中的意见变成标注

在设计评审或审批会议上，对屏幕共享资料的意见（"这个合计不对"、"第 3 页的箭头方向反了"）是口头提出的，能留在会议纪要里，却留不到对应的页面上。`docsvg annotate import-remarks` 把模型从录像中提取的意见候选变成资料上的标注（issue [#436](https://github.com/ryusui-hiro/document-svg/issues/436)）：模型负责听和看，页面和位置由 docsvg 自己决定。

页面由录像帧与各页绘制结果的比较决定；位置由意见所引用的文字在该页中的查找结果决定。模型申报的页码只用来对照，因此一个自信但错误的页码不会让标注挪位。每条标注都是需要人审阅的提议（`needs_review`），在有人决定之前都画成"未确认"。帧和引文都无法确认的意见会作为"位置未定的意见"连同原因保留下来。docsvg 不调用模型、不向任何地方发送内容，也不保存录像。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。参见[安装](installation.md)。
- docsvg 读取后的资料：`docsvg manifest --output` 写出的文件夹，或原文件本身（参见[锚点与标注](annotations.md)）。
- 想核对的时刻的录像静帧（PNG 或 JPEG），列在帧列表中（见下文）。docsvg 不解码视频，请用你惯用的工具截取静帧。如果"录像"是会动的 SVG，[`docsvg motion read`](video-read.md) 的输出文件夹可以直接当作帧列表。
- 符合 `schemas/1.0/meeting-remarks.schema.json` 的模型意见候选 JSON（用 `docsvg annotate import-remarks --schema` 输出该 schema）。如何得到由你决定；只有在明确决定时、并在组织允许的范围内，才把录像发给模型。
- 仓库中的合成 fixture `tests/fixtures/meeting-remarks/`（由 `scripts/generate-meeting-remarks-fixtures.py` 写出）：用 draw.io 做的虚构三页审批资料、它的上一版、第 2 页和第 3 页几乎相同的资料，以及伪造的模型回复。帧由 `tests/meeting_remarks.rs` 从页面绘制。

## 导入意见 {#quick}

<!-- tabs -->
### 命令行

```bash
# 交给模型的 schema（适用于 Structured Outputs 的 strict 模式）
docsvg annotate import-remarks --schema > meeting-remarks.schema.json

# 决定页面和位置，写出标注、报告和叠加层
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json \
  --output remarks-annotations.json --report remarks-report.json --overlay remarks-overlay

# 放进会话的审阅队列，由人批准或驳回
docsvg session open --manifest anchors/deck/manifest.json \
  --session-id s-review --level review --output s-review.json
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json --session s-review.json --commands queue.json
docsvg session replay s-review.json queue.json \
  --manifest anchors/deck/manifest.json --output s-review.json
```

### Rust

```rust
use document_svg::sdk::{self, remarks, IndexOptions};

let document = sdk::index_path("deck.drawio".as_ref(), &Default::default(), IndexOptions {
    include_svg: true,
    ..IndexOptions::default()
})?;
let svgs: Vec<_> = document.pages.iter().map(|p| p.svg.clone().map(String::into_bytes)).collect();
let pages = remarks::page_images(&document.manifest, &svgs).map_err(anyhow::Error::msg)?;
let candidates: remarks::RemarkCandidates = serde_json::from_slice(&std::fs::read("remarks.json")?)?;
let frames = vec![remarks::RecordingFrame {
    seconds: 55.0,
    image: image::open("frame-055.png")?.to_rgba8(),
    sha256: "…".into(), // PNG 文件的 SHA-256
    crop: None,
}];
let report = remarks::import_remarks(&candidates, &document.manifest, &document.indexes(),
                                     &pages, &frames, &candidates.recording.sha256,
                                     &remarks::ImportOptions::default());
for placed in &report.annotated {
    println!("{} on {} at {:?}", placed.remark_id, placed.page_id, placed.document_text);
}
```
<!-- /tabs -->

帧列表用 SHA-256 标识录像，用秒数和相对于列表所在文件夹的路径标识每张静帧：

```json
{
  "schema": "document-svg/recording-frames",
  "schemaVersion": "1.0",
  "recordingSha256": "4c2185cea6bbe306…",
  "frames": [
    {"seconds": 55, "path": "frames/frame-055.png"},
    {"seconds": 135, "path": "frames/frame-135.png", "crop": [45, 159, 704, 402]}
  ]
}
```

在 fixture 上（帧由测试绘制）输出如下（节选）：

```text
frame 55 s: matched page-0002 (page-0002 0.9453, page-0001 0.4559)
frame 125 s: no_match (page-0002 0.343, page-0001 0.3391)
annotated r-total on page-0002 at "3,448,000 円"
annotated r-claim-mismatch on page-0002 at "配線工事"; the model said page 3; the frame(s) at 62 s show page-0002
unplaced r-not-on-page (quote_not_found): the frames show page-0002; "保守契約" was not found in the indexed text at any normalisation level
unplaced r-no-page (page_not_found): the model named page 7 and the document has 3 page(s); the remark is kept for a person rather than placed by the frames alone
unplaced r-old (stale_revision): made on revision 1e83960e… of the document, which is now 6fae2d52…; import it against that revision, then carry the annotations over with docsvg annotate reanchor
5 of 14 remark(s) annotated on doc-6fae2d52b28e4a84 (2 flagged), 9 kept without a place; 17 frame(s). Every annotation needs a person's review.
```

所有意见都成为标注时退出状态为 0；有位置未定的意见、候选被拒绝或文件无法读取时为 1。

## 意见候选 {#candidates}

所有字段都是必填，可省略的字段为 `null`，因此该 schema 可以用于 Structured Outputs 的 strict 模式。`document`、`recording` 和 `origin` 由你的应用填写，而不是模型。

| 字段 | 内容 |
| --- | --- |
| `document.revision` | 会议中展示的资料的 `sourceSha256`；`documentId` 可为 `null` |
| `recording.sha256` | 录像文件的 SHA-256。给出 `--recording FILE` 时会与该文件核对（只为计算哈希而读取） |
| `origin` | `provider`、`model`、`runId`、`promptVersion`；复制到每条标注 |
| `remarks[].startSeconds`、`endSeconds` | 录像中的时间范围，从开头起的秒数 |
| `remarks[].summary` | 用一句话概括所说的内容。不是逐字稿 |
| `remarks[].quote` | 意见所指的页面文字，原样照抄；不指向文字时为 `null` |
| `remarks[].pages` | 模型认为当时屏幕上显示的页码（从 1 起）；只用于与帧对照 |
| `remarks[].observation` | `observed`（听到并看到）或 `inferred`（推断得出），与检查配方 external 步骤的记录方式相同 |
| `remarks[].revision` | 意见针对的不是 `document.revision` 时，所针对的版本 |
| `remarks[].confidence` | 保持模型给出的值不变，不当作概率 |

一个可作参考的提示（这里没有运行任何模型）：

```text
Watch the recording of a review of the attached deck. List every remark about
the deck: when it was made (start and end seconds), what was said in one
sentence, the exact words on the slide it points at (copy them, or null),
which page numbers were on screen, and whether you heard and saw it
(observed) or concluded it (inferred). Do not transcribe the meeting.
```

## 页面如何决定 {#pages}

每一帧都与每一页比较。屏幕共享中的页面会缩小并带有边距（有时旁边还有发言人画面），所以先裁切帧：有你给的 `crop` 就按它裁，否则裁到与四角颜色不同的部分的外接矩形。两者都画在白底上，最长边缩到 256 像素，得分取 `render_svg` 对参考图给出的结构（SSIM）分与边缘分的平均，并取整页与按内容裁切后的页面两者中较好的一个。

| 帧的判定 | 条件 |
| --- | --- |
| `matched` | 某一页得分不低于 `--min-score`（默认 0.7），并且比其他达到该分数的页面都高出至少 `--min-margin`（默认 0.05） |
| `ambiguous` | 两页或更多页得分不低于 `--min-score`，且彼此相差不到 `--min-margin`；不选任何一页 |
| `no_match` | 没有页面达到 `--min-score` |

一条意见查看从 `startSeconds - --slack` 到 `endSeconds + --slack`（默认 0）之间的帧。若这些帧显示同一页，就定为该页；若有模糊的帧，或不同帧显示不同页面，则连同候选一起作为 `ambiguous_page` 保留。在 fixture 上，按帧宽的 55% 至 90% 绘制的页面与自身的得分为 0.93 至 0.998，与资料其他页面最高 0.61，与没有页面的桌面最高 0.35，两张几乎相同的页面相差 0.002；默认值只根据这些数字确定。

即使模型申报的页码与帧所显示的页面不同，标注仍放在帧所显示的页面上，并在报告和审阅历史中留下 `page_claim_mismatch` 标记。申报了资料中不存在的页码的意见会在这一步停止。

## 位置未定的意见 {#unplaced}

| `reason` | 条件 |
| --- | --- |
| `invalid`、`duplicate_id`、`outside_recording` | 没有 id 或概括、时间颠倒、id 重复，或超出 `durationSeconds` |
| `stale_revision` | 针对资料的其他版本：在那个版本上导入，再用 `docsvg annotate reanchor` 迁移 |
| `page_not_found` | 模型申报了资料中没有的页码 |
| `no_frame` | 意见的时间内没有帧：不只凭模型的申报决定页面 |
| `frame_unmatched` | 该时间的帧没有显示本版本的任何页面（其他窗口、其他版本） |
| `ambiguous_page` | 帧无法区分页面，或不同帧显示不同页面；`candidates` 列出候选 |
| `no_quote` | 页面已确定但意见没有引用任何文字；`pageId` 给出该页 |
| `quote_not_found`、`quote_not_on_page`、`quote_ambiguous` | 引文不在任何页面、在其他页面（`foundOn`），或在该页出现不止一次；查找方式与[有据回答](grounded-answers.md#normalization)相同（精确、空白、NFKC、连字符断词） |

报告（`schemas/1.0/meeting-remarks-report.schema.json`）保留每条位置未定的意见及其概括、引文、时间和查看过的帧，以及每一帧对所有页面的得分。

## 标注 {#annotations}

每条标注用 `TextQuoteSelector`（资料自身的文字及其上下文）和 `TextPositionSelector` 指向已确定的页面。其 `origin` 为 `ai`，带有 provider、model、run id、prompt version 和原样保留的模型 `confidence`，证据如下：

```json
{"kind": "media_time_range", "mediaSha256": "4c2185cea6bbe306…",
 "startSeconds": 52, "endSeconds": 58,
 "note": "the stretch of the recording the model gave for this remark; …"}
```

其后是决定页面的每一帧的 `frame` 证据（秒数、哈希和得分）以及找到的 `text`。`media_time_range` 是 `schemas/1.0/annotation.schema.json` 新增的证据类型，`docsvg annotate validate` 会要求其哈希和时间。录像、帧和逐字稿都不会写进 sidecar。`--into SIDECAR` 会把标注加入同一版本的现有 sidecar，不覆盖人制作或决定过的内容。

所有标注都是 `needs_review`。在默认绘制（`docsvg annotate overlay`、`draw_annotations`、`--overlay`）中，尚无人决定的标注画成虚线，标签末尾带 `(unconfirmed)`，其分组带有 `data-review-status`；没有审阅状态的 COCO 和 YOLO 导出会用警告列出未确认的标注。人在[会话](sessions.md)中批准或驳回；资料的下一版用 `docsvg annotate reanchor` 迁移。

## 未验证的事项 {#unverified}

没有运行任何模型，也没有使用真实录像。以下事项尚未确认：

- 读视频的模型能接受多长、多大的录像（提供方文档给出的是单张图片和单段音频的上限，而不是整段录像的上限）。
- 视频读取（例如 GPT-6.3 Astra 的 `video_read`）能否与 Structured Outputs 在同一请求中使用。
- 模型区分发言人的能力，以及时间的精确程度。
- 在真实的屏幕共享上相似度是否足够：视频压缩、鼠标指针、应用工具栏、幻灯片切换和动画都不在合成帧中，阈值仅据此确定。
- 能否把录像发送到外部 API 取决于组织的规定。docsvg 不发送任何内容；只有在人明确执行时才发送。

## 注意事项 {#pitfalls}

> [!WARNING]
> 标注只说明意见时刻的帧显示了该页，且引用的文字在该页上。它不说明模型听对了意见，也不说明意见是正确的。每一条都要审阅。

> [!WARNING]
> 幻灯片旁边有发言人画面、工具栏或其他窗口的帧，会被裁到所有与四角不同的部分，结果与任何页面都对不上。请为这些帧给出 `crop`。

> [!WARNING]
> 两张相似的页面无论给多少帧都会保持 `ambiguous`；docsvg 不会凭引文选其中一页。请在资料中让它们可以区分，或手动放置这些意见。

> [!WARNING]
> 降低 `--min-margin` 或 `--min-score` 会让原本保留的意见凭猜测变成标注。请先在自己的录像上查看报告中的得分再调整。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：sidecar、选择器、叠加层和重新锚定。
- [标注会话](sessions.md)：人批准或驳回提议的地方。
- [有据回答的核验](grounded-answers.md)：查找文字时所用的引文规范化。
- [把 SVG 动效作为视频给模型看](video-read.md)：把会动的 SVG 的帧交给读视频的模型。
- [功能一览](capabilities.md)：各运行时中的 `meeting_remarks` 操作。
