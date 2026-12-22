# 真实文档的转换结果

用 docsvg 转换了 20 个公开文件（政府说明资料、论文、业务流程图、数据模型、建筑模型），按用途整理哪些做得到、哪些做不到。

其他指南使用的是为本仓库制作的文档。本页使用的则是为其他目的制作并公开的文件。这里的数字和输出，都是用从 `main` 构建的 docsvg 实际得到的。

## 开始之前 {#before}

- docsvg，参见[安装](installation.md)。本页的结果需要 2.3.0 之后的修复。
- 文件清单 [`examples/real-documents/corpus.json`](../../../examples/real-documents/corpus.json)，列出每个文件的发布地址、SHA-256 和许可证。除下面图中的两个以外，文件本身不在仓库里。

## 用途与结果一览 {#quick}

一条命令即可取得清单上的文件。哈希不一致的文件会被丢弃。缓存中的文件名为 `SHA256.格式`；下面的命令使用发布时的文件名。

```bash
python3 scripts/fetch-scout-corpus.py examples/real-documents/corpus.json --cache real-docs
docsvg scout run examples/real-documents/corpus.json --cache real-docs --output record.json
```

| 想做的事 | 试用的文件 | 结果 |
|---|---|---|
| [不用 Office 查看和分发幻灯片](#slides) | 日本数字厅的说明资料，PowerPoint 52 页 | 52 页全部转换，警告 0 条 |
| [在浏览器里阅读 Word 报告](#word) | 两份政府数据模型报告 | 两份都已转换；有 1 条警告，说明未绘制的大括号 |
| [让 AI 阅读幻灯片和论文](#ai) | 同一份资料和两篇软件论文 PDF | 52 页约 16,600 个 token，每篇论文 6,300～7,000 个 |
| [把 AI 的回答与原文核对](#verify) | 同一份资料和故意混入错误的回答 | 5 条论断中的 3 条错误全部指出 |
| [与相关人员一起确认业务流程](#process) | 4 个 BPMN 参考文件 | 全部转换，其中 2 个有警告 |
| [把数据模型画成图](#models) | 政府数据模型的 4 张类图 | 全部显示字段，警告 0 条 |
| [从大型 Excel 清单中取出需要的部分](#sheets) | 政府代码表，打印 184 页 | 184 页全部转换，警告 0 条 |
| [不用 CAD 查看建筑和桥梁模型](#models-3d) | 建筑和桥梁的 IFC 文件 | 能看出形状，但不显示尺寸和属性 |
| [发布 draw.io 图表](#drawio) | 数据流图、ER 图、户型图 | 2 张警告 0 条；户型图的家具变成矩形 |

## 不用 Office 查看和分发幻灯片 {#slides}

**问题。** 需要在没有 Office 的电脑或浏览器里查看政府机构或客户发来的 PowerPoint，又不能把它交给在线转换服务。

```bash
docsvg 411_GIF説明資料.pptx --output out/slides
```

试用的是[政府互操作性框架（GIF）](https://github.com/digital-go-jp/GIF)的说明资料（CC0，日语），共 52 页，包含图解、表格、照片和 SmartArt。每页成为一个 SVG。文字仍是文字，可以在浏览器里搜索。需要分发时，可以[把 SVG 文件夹合并成 HTML 图库或 PDF](cli.md#reverse)。

**做不到的事。**

- 换行位置与 PowerPoint 不完全相同。docsvg 按估算的文字宽度换行，长段落每行会相差几个字。
- 动画和视频不会播放。
- 如果查看者的电脑没有文件指定的字体（这份资料是 Meiryo），会用其他字体显示。

## 在浏览器里阅读 Word 报告 {#word}

**问题。** 规格书或报告以 Word 文件送来。用手机或没有 Office 的电脑阅读的人，也应该看到带编号的标题、图和表。

```bash
docsvg 451-9_実装データモデル_見積（β版）.docx --output out/report
```

试用的是 [GIF](https://github.com/digital-go-jp/GIF) 的两份报告：总体概要（430）和报价数据模型（451-9）。章节编号、标题底纹、首行缩进、①②③ 列表、目录、脚注、图以及跨页的表格，都会按页成为 SVG。

**做不到的事。**

- 分页位置与 Word 不同。这两份报告在 LibreOffice 中是 16 页和 15 页，在 docsvg 中是 15 页和 13 页，主要因为表格的行排得更紧。要说“第 9 页的表”时，请先与 Word 文件对照页码。
- 不绘制没有文字的形状。报价单示意图旁边的大括号没有画出来，并给出 1 条警告。
- 文字不会环绕图片。

## 让 AI 阅读幻灯片和论文 {#ai}

**问题。** 模型打不开原文件；给它图片，又会把数字和标题配错。

```bash
docsvg prompt 411_GIF説明資料.pptx --mode text > slides.txt
docsvg prompt 10.21105.joss.05713.pdf --mode text > paper.txt
```

```text
(82.9, 196) 法人番号
(118.9, 218.7) 自由に利用可能(*) 。国税庁の法人番号公表サイト、gBizInfoで確認可能
(82.9, 242.8) 学校コード
```

这是第 36 页的一部分。每行都带有从左上角算起的位置，从缩进就能看出哪段说明属于哪个标题。在论文里，左侧边栏的日期和审稿人姓名也能凭 `x` 与正文区分开。

| 文件 | 篇幅 | 估算 token 数 |
|---|---|---|
| 说明资料（PowerPoint） | 52 页 | 约 16,600 |
| 论文 [PyDGN](https://doi.org/10.21105/joss.05713)（PDF，CC BY 4.0） | 5 页 | 约 7,000 |
| 论文 [10.21105/joss.06599](https://doi.org/10.21105/joss.06599)（PDF，CC BY 4.0） | 5 页 | 约 6,300 |
| 报告 430、451-9（Word） | 15 页、13 页 | 约 6,300、约 7,100 |
| 代码表（Excel） | 184 页 | 约 128,000 |

像代码表这样大的文件，请用 `--pages` 只传需要的页，或用 `--max-tokens` 限制。

**做不到的事。** 不读取照片和截图里的文字。这份资料里也有以图片形式粘贴的表格。

## 把 AI 的回答与原文核对 {#verify}

**问题。** AI 的回答即使带有页码和引文，是否真的写在那里，仍要有人打开文件确认。

```bash
docsvg annotate verify-answer answer.json --input 411_GIF説明資料.pptx
```

为了说明核对的作用，这里手写了 2 条正确和 3 条错误的论断，并不是模型的回答。

```text
models supported (1 of 1 citation(s) found)
  citations[0] on page-0031 (matched at level whitespace): "コアデータモデルは、「連絡先」、「アクセシビリティ」、「子供預\nかり情報」の3つの追加データモデルが定義されています。"
where supported (1 of 1 citation(s) found)
  citations[0] on page-0036: "国税庁の法人番号公表サイト、gBizInfoで確認可能"
wrong-count number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0031: "3つの追加データモデルが定義されています"
  number_mismatch at values[0]: 4 is not in the cited text
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote was not found in the indexed text of page-0035 but matched on page-0036
made-up quote_not_found (0 of 1 citation(s) found)
  quote_not_found at citations[0]: "不動産IDは2025年度に義務化" was not found in the indexed text at any normalisation level
unsupported: 2 of 5 claim(s) supported, 0 inferred only, 3 not; 3 of 5 citation(s) found on gif-411 (52 page(s), 52 index(es)), 2 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

即使引文在幻灯片里分成两行也能找到。数字不符、页码不符、原文没有的引文，会分别以不同的理由剔除。回答的写法见[有据回答的核验](grounded-answers.md)。

**做不到的事。** 只能说明引文确实在那里、数字一致，不判断引文理解得是否正确，也不判断是否遗漏了重要内容。

## 与相关人员一起确认业务流程 {#process}

**问题。** 业务流程用建模工具绘制，而需要确认的人没有这个工具。

```bash
docsvg C.1.0.bpmn --output out/process
```

![从收到发票到付款的业务流程。虚线箭头表示两个组织之间传递的消息](https://ryusui-hiro.github.io/document-svg/assets/samples/real/invoice-receipt.svg)

*图：BPMN Model Interchange Working Group 的参考文件 C.1.0（[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)），由 docsvg 转换。*

这些[参考文件](https://github.com/bpmn-miwg/bpmn-miwg-test-suite)是为检验各工具之间能否交换图表而公开的。组织之间的消息、数据、注释以及期限等图标，都出现在作者放置的位置。

| 文件 | 结果 |
|---|---|
| A.4.1、C.1.0 | 警告 0 条 |
| B.2.0 | 警告：省略了 3 个没有形状的元素 |
| C.7.0 | 警告：省略了 1 个不知属于哪个元素的形状 |

**做不到的事。** 不绘制任务类型（人工、服务等）的图标和循环标记。没有位置信息的 BPMN 文件无法转换。也不检查流程本身是否正确。

## 把数据模型画成图 {#models}

**问题。** 数据模型以 Mermaid 文本管理，而需要确认字段的业务人员看不懂文本。

```bash
docsvg 451-9-1_見積データモデル_クラス図.mmd --output out/model
```

![报价信息的类图。报价信息列出 17 个字段，箭头指向劳务、经费和杂费明细](https://ryusui-hiro.github.io/document-svg/assets/samples/real/estimate-model.svg)

*图：日本数字厅 GIF 的报价数据模型（[CC0](https://creativecommons.org/publicdomain/zero/1.0/)），由 docsvg 转换。*

试用了避难所、健康检查、采购和报价 4 张类图，字段、关系名称和多重性都没有警告地显示出来。用 Git 管理文本，并[在 CI 中重新生成 SVG](ci.md)，设计文档里的图就不会过时。

**做不到的事。** 布局由 docsvg 决定，位置与 Mermaid 官方工具不同。字段多的类并排时，图会很宽。

## 从大型 Excel 清单中取出需要的部分 {#sheets}

**问题。** 代码表分布在 16 个工作表里，只想确认其中一类，或只把那一类交给模型。

```bash
docsvg 491-2_コード_コード一覧_20240814.xlsx --output out/codes
grep -l "<title>交通" out/codes/*.svg
docsvg prompt 491-2_コード_コード一覧_20240814.xlsx --mode text --pages 77-88
```

这份打印出来有 184 页的清单，按打印设置分页转换。每页的标题是工作表名和其中的页码，例如 `交通 (1/12)`，所以用上面的 `grep` 就能找到需要的工作表所在的页。

**做不到的事。** 不重新计算公式，显示的是文件中保存的值。也不能排序或筛选。

## 不用 CAD 查看建筑和桥梁模型 {#models-3d}

**问题。** 想在不打开专用软件的情况下，确认收到的 IFC 文件是不是要找的那一个。

```bash
docsvg Infra-Bridge.ifc --output out/bridge
```

试用了 [buildingSMART 示例](https://github.com/buildingSMART/Sample-Test-Files)（CC BY 4.0）中的一座建筑和一座桥。可以看出屋顶和桥墩的形状。

**做不到的事。** 不显示材料、属性、单位和轴网，两个文件的警告里都写明了这一点。它是从一个方向看的图，不能测量，也看不到内部。建筑的文件里有一个离得很远的指北针，为了容纳两者，建筑画得很小。

## 发布 draw.io 图表 {#drawio}

**问题。** 图用 draw.io 绘制，但只想让读者看到图，而不是编辑界面。

```bash
docsvg data-flow.drawio --output out/diagram
```

试用了 draw.io 的 3 个[公开示例](https://github.com/jgraph/drawio-diagrams)（Apache-2.0）。数据流图和 ER 图的警告为 0 条。

**做不到的事。** 户型图里的家具来自形状库，因此画成了矩形，并给出 17 种警告。墙、门和尺寸都在。用 `--stencils` 传入 draw.io 的形状库文件，这些形状也能画出来。

## 注意事项 {#pitfalls}

> [!WARNING]
> **这只是 20 个文件。** 同一格式的其他文件结果可能不同。请用自己的文件试一试，并查看 `conversion.json` 中的警告。

> [!WARNING]
> **警告 0 条不代表与原文件外观相同。** 它只表示没有 docsvg 已知的省略。换行位置和字体的差异不会产生警告。分发之前请亲眼确认。

> [!WARNING]
> **转换不会改变文档的版权。** 即使是公开的文档，能否分发转换后的页面仍取决于原来的许可证。其中的照片和插图可能另有条件。

## 相关页面 {#related}

- [用公开文件寻找转换缺陷](scout.md): 批量试用自己选择的公开文件，并记录问题。
- [PDF 与 Office 文档](office.md): 各格式绘制什么、省略什么。
- [图表](diagrams.md): draw.io、BPMN、Mermaid 等图表。
- [有据回答的核验](grounded-answers.md): 回答的写法和全部判定。
- [阅读转换报告](reports.md): 警告的含义，以及哪些页需要人来确认。
