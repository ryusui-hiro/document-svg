# 机器人作业卡

机器人作业卡把机器人的作业（观察、抓取、放置、检查）记录下来，并让每一步都保留它所依据的竣工图或作业标准中的位置；`docsvg workcard` 会先确认这些位置的内容没有变化，然后才允许执行这张卡。

适用于图纸和作业标准会被修订的工位：例如写明哪个零件放进哪个槽位的托盘布置图，或写有负载上限和安全保持的作业标准。卡片为每条依据记录文档 ID、源文件 SHA-256、显示修订版、页、SDK 选择器和标注 ID、引用的文字以及带单位的类型化值。文档被修订后，卡片会变为过期（stale）并被阻止，绝不会被自动改指向新修订版。docsvg 不驱动任何机器人：执行止于适配器边界，随附的唯一适配器是一个只读取固定观测结果的假适配器。

## 开始之前 {#before}

- `PATH` 中有高于 2.3.0 的 `docsvg`。参见[安装](installation.md#cli)。
- docsvg 能转换的文档及其[锚点与标注](annotations.md)，以及读取卡片所需数值的[检查配方](inspection-recipes.md)。
- 卡片规格：带有 `{依据ID}` 占位符的卡片，以及每条依据在哪里找到。`tests/fixtures/workcard` 中有完整示例（`tray-kitting.spec.json`），附有自制的四个修订版托盘图纸、作业标准 PDF 及其标注边车文件和假适配器脚本，均由 `scripts/generate-workcard-fixtures.py` 生成。

## 生成并检查卡片 {#run}

```bash
docsvg workcard generate tray.spec.json --recipe tray.recipe.json \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --annotations procedure=ws12.annotations.json --output card.json
docsvg workcard validate card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --adapter fake.json
docsvg workcard review card.json submit --by alice
docsvg workcard review card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off card.json --role operator --by carol
docsvg workcard render card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --output card/
```

```text
tray-kitting-t1 revision 1: current, 10 of 10 evidence resolved, executable: false
  the card is draft and not approved for this content
tray-kitting-t1 revision 1: in_review (sha256:05ba7c99…)
tray-kitting-t1 revision 1: approved (sha256:05ba7c99…)
tray-lock released by operator
tray-kitting-t1: 15 file(s) in card; 10 evidence crop(s), 0 not drawn
```

1. **generate** 在文档上计划一次配方，并从配方步骤或标注中取得每条依据。从文档读出的值替换占位符（`T-1/{p101-slot}` 变为 `T-1/A`），并填入引用它的步骤参数。目标缺失或有多个候选时不生成卡片，并说明是哪一个。
2. **validate** 检查卡片本身（未定义或重复的对象、相互冲突的目标、依赖循环、与依据不符的参数、未声明的能力）；加上 `--doc` 时，还在当前文档上解析每条依据。
3. **review** 把批准绑定到卡片内容的摘要。只有审阅中的卡片才能批准，而且需要对同一内容验证为 `current` 的结果；之后内容的任何改动都会撤销批准。
4. **sign-off** 在已批准的内容上解除某个角色的安全保持。
5. **render** 根据 JSON 绘制可打印的 A4 卡片（SVG 和 PDF），为每条依据附上在页面上框出位置的裁切图，并写出带哈希的包。

退出状态 0 表示 generated、current、approved、rendered 或 completed；1 表示 blocked、invalid、stale、broken、refused 或未完成；2 表示有文件无法读取。

## 卡片内容 {#card}

卡片（`schemas/1.0/work-card.schema.json`）包含 `cardId` 和 `revision`、任务及其配方、所读修订版的文档、依据、对象、位置、前置条件、安全保持、步骤、步骤所需的能力、审阅状态和签核。未知的键会被拒绝，因此不认识保持或前置条件的读取方不会悄悄丢掉它们。

- **依据**要么从文档读取（`basis: document`），要么是推断的（`basis: inferred`，作为警告报告）。选择器按优先顺序排列：先是属于某一渲染版本的元素 ID，再是带前后文的文字引用，后者不依赖渲染版本。
- **步骤**包含动作（`observe`、`pick`、`place`、`move`、`inspect`、`wait`）、对象和目的地、带依据的类型化参数、必须先完成的步骤（`after`）、前置条件、保持和预期结果。顺序由 `after` 决定，而不是列表中的位置。
- **判定**有 `object_at`、`locations_empty`、`quantity` 和 `hold_released`。页面坐标绝不是机器人位姿：位姿带有自己的坐标系、单位和标定修订版。

## 修订与过期卡片 {#revisions}

```bash
docsvg workcard validate card.json --doc drawing=tray-rev-c.svg --doc procedure=ws12.pdf --recipe tray.recipe.json
```

```text
evidence p102-slot: stale; on the current revision it is resolved by recipe and reads C
evidence p103-slot: stale; on the current revision it is resolved by recipe and reads B
tray-kitting-t1 revision 1: stale, 3 of 10 evidence resolved, executable: false
  a document changed since the card was made; the card is blocked and its evidence is not re-pointed
```

在生成卡片的修订版上，每条依据为 `resolved`、`orphaned`、`ambiguous` 或 `changed`（该处文字已不是引用的内容）。在同一文档的其他修订版上则为 `stale`；加上 `--recipe` 时会重新计划配方，说明它现在在哪里、值是否变化，不加时则查找引用文字。无论哪种情况卡片都不会被修改：请生成卡片的新修订版并审阅它。

## 运行与适配器 {#runs}

```bash
docsvg workcard evaluate card.json --observation seen.json --calibration cal-2026-12-01
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --max-steps 3 --output run.json
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --resume run.json --output run.json
```

- **evaluate** 在一次观测上判定前置条件和预期结果，每次结果相同。其他标定下的观测、未看到或看到两次的零件都是 `unconfirmed`，绝不是 `satisfied`。
- **run** 拒绝不是 current、未针对其内容批准、或需要适配器不提供的能力的卡片。每个步骤的操作 ID 由运行、卡片摘要和步骤得出，因此重发或恢复时发送的是同一个 ID，已完成的步骤不会再次发送。只有之后的观测满足预期结果时步骤才算完成；适配器回答 `success` 但零件在别处时，该步骤失败。位于未解除保持之后的步骤为 `held`，不会发送。
- **适配器边界**是 `RobotAdapter` trait（`capabilities`、`observe`、`execute`）。抓取位姿、运动规划、接触和关节限制都属于适配器；docsvg 从不发送从页面读取的坐标。

## 从代码和代理中使用 {#api}

```rust
use document_svg::workcard::{self, ValidateOptions};
let report = workcard::generate(&spec, Some(&recipe), &documents);
let validation = workcard::validate(&card, &ValidateOptions { documents: &current, recipe: None, adapter: Some(&capabilities) });
```

- **Rust：** `document_svg::workcard::{generate, validate, validate_value, review, sign_off, evaluate, run, render_card, export_bundle, load_bundle, card_from_svg}`，以及 `RobotAdapter` trait 和 `FakeAdapter`。
- **MCP：** `validate_work_card` 检查卡片，给出文档时还检查其依据；不写入任何内容，也不向机器人发送任何东西。
- **Node.js、Python 和 WebAssembly：** 未提供；请运行 `docsvg workcard`。

## 注意事项 {#pitfalls}

> [!WARNING]
> **没有在机器人上运行过任何东西。** 没有驱动或测试过任何机器人、仿真器、ROS 或视觉-语言-动作模型。假适配器证明的是约定（操作 ID、恢复、保持、依据观测完成），而不是任何动作是安全的。

> [!WARNING]
> **generate 和 validate 使用相同的转换选项。** 元素 ID 属于某一渲染版本。不同的 docsvg 版本或选项会得到不同的 `renditionId`，即使源文件相同，卡片在重新生成之前也是 stale，裁切图也不会绘制。

> [!WARNING]
> **批准的是内容，不是文件。** 修改步骤、保持或数值都会撤销批准和所有签核。审阅状态绑定摘要并保存在卡片中，不是[标注会话](sessions.md)。

> [!WARNING]
> **卡片验证的是依据，不是任务本身。** current 的卡片只说明文档仍然写着它引用的内容；槽位或负载上限是否正确，由批准的人判断。

## 相关页面 {#related}

- [检查配方](inspection-recipes.md)：读取卡片数值的配方。
- [从示范起草作业卡](demonstrations.md)：从人示范的录像起草卡片和草图。
- [锚点与标注](annotations.md)：卡片依据使用的选择器和边车文件。
- [模板](templates.md)：绘制可打印卡片的模板引擎。
- [命令行](cli.md)：`docsvg` 的所有子命令。
