# 检查配方

检查配方把某人演示过一次的检查（找到一个值、连同单位读出来、与上限比较、给不合格的地方加标注）保存为带类型的 JSON，`docsvg recipe` 在同一类的其他文档上不使用任何模型地重复它。

适用于同一份表单、报告或表格被反复检查的场景：例如用规格表核对泵检验报告，用订单核对送货单。它读出的每个值都带着读取来源的元素；它提出的每条标注都要等人接受或拒绝。同一套约定在 Rust（`document_svg::sdk::recipe`）、Node.js、WebAssembly 和 MCP 服务器中都可以使用。

## 开始之前 {#before}

- `PATH` 中有比 2.3.0 更新的 `docsvg`。参见[安装](installation.md#cli)。
- docsvg 能转换的文档，以及它们的[锚点与标注](annotations.md)：配方的提议就是边车文件里的普通标注。
- 一个配方。`tests/fixtures/recipe/recipes/pump-inspection.recipe.json` 是完整的示例，同一文件夹里还有可以试用的自制文档。

## 运行配方 {#run}

```bash
docsvg recipe validate pump.recipe.json
docsvg recipe plan pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --output run.json
docsvg recipe dry-run pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --annotations notes.json
docsvg recipe apply run.json --annotations notes.json --doc report=report-b.pdf --doc spec=spec.xlsx
```

```text
acme-pump-inspection revision 2: 0 error(s), 0 warning(s)
run-86626b6496664197 planned: 5 target(s), 5 resolved, 1 finding(s), 1 proposal(s)
completed: 1 applied, 0 already there, 0 unchanged, 0 as conflicting candidates, 0 refused, 0 pending; sidecar revision 1
```

这三个阶段可以分别使用：

1. **检查**（validate）在运行任何东西之前检查配方：结构、步骤类型、步骤之间的引用、值的类型、单位、限制以及给定的变量。
2. **计划**（plan 或 dry-run）只读取文档，什么都不改。结果是一份运行记录（`schemas/1.0/recipe-run.schema.json`）：读取的文档版本和显示版本，每个目标是 `resolved`、`missing`、`ambiguous`（附候选）还是 `unsupported`，每一步带类型的值和依据，发现的问题，以及将要提出的标注和各自的操作 ID。`dry-run` 还会说明应用后会新增、更新哪些标注，哪些会放在人的标注旁边。
3. **应用**（apply）先确认文档和边车文件仍是计划时的版本，再在调用方允许的范围内（`--allow add,update,conflict`、`--max-operations`）把提议写入边车文件。

退出状态为 0 表示有效、已计划、已应用或已重现；为 1 表示无效、受阻、不适用、未决、被拒绝或不一致。

## 编写配方 {#write}

```json
{
  "schemaVersion": "1.0",
  "recipeId": "acme-pump-inspection",
  "revision": 2,
  "confirmation": {"status": "confirmed", "by": "inspection-lead"},
  "documents": [
    {"role": "report", "family": "acme-pump-inspection-report", "formats": ["pdf"],
     "markers": {"all": ["ACME Pump Inspection Report", "Form IR-7"]}, "annotate": true},
    {"role": "spec", "family": "acme-pump-specification", "formats": ["xlsx"]}
  ],
  "requiredItems": ["model", "pressure"],
  "steps": [
    {"id": "model", "type": "extract", "as": "string",
     "target": {"by": "label", "label": "Model No.", "value": "auto"}},
    {"id": "pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "label", "label": "Discharge pressure", "under": "Measurements"}},
    {"id": "spec-pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "column", "document": "spec", "column": "Max pressure",
                "row": {"column": "Model", "equals": {"step": "model"}}}},
    {"id": "pressure-kpa", "type": "convert_unit", "input": {"step": "pressure"}, "to": "kPa"},
    {"id": "limit-kpa", "type": "convert_unit", "input": {"step": "spec-pressure"}, "to": "kPa"},
    {"id": "pressure-ok", "type": "assert", "left": {"step": "pressure-kpa"}, "op": "le", "right": {"step": "limit-kpa"}},
    {"id": "flag-pressure", "type": "propose_annotation", "when": {"step": "pressure-ok", "outcome": "fail"},
     "on": "pressure", "body": {"label": "over-limit", "comment": "{pressure-kpa} is above {limit-kpa}"}}
  ]
}
```

| 步骤 | 作用 |
| --- | --- |
| `query` | 查找一个元素。 |
| `extract` | 从目标或 query 找到的元素（`from`）读取 `string`、`number`、`quantity` 或 `boolean`。 |
| `convert_unit` | 把一个量换算到同一量纲的另一个单位（压力、温度、长度、质量、时间、电压、电流、功率、频率、转速、流量、比率）。 |
| `compare`、`assert` | `eq`、`ne`、`lt`、`le`、`gt`、`ge`，可加 `tolerance`。`assert` 不成立时记为发现的问题。 |
| `propose_annotation` | 在 query 或 extract 的元素上提出标注，值通过 `{step}` 占位符填入，读取过的元素作为依据。 |
| `external` | 由引擎之外（模型、人、服务）做出的判断，参见[模型的判断](#external)。 |

目标用文档里写的内容来指定，而不是演示时点击的位置：`by: "label"`（冒号后、标签右侧或下方的值；可用标题 `under`、`page` 或按页面比例表示的 `within` 缩小范围）、`by: "column"`（键列为某值的那一行中、某个列标题下的单元格）、`by: "text"`、`by: "source"`（单元格或形状引用，仅限引用能指向单个元素的格式）和 `by: "element"`（元素 ID，只在取出它的那份文档里有效，检查时会给出警告）。

量的单位先从值本身读取（`0.38 MPa`），没有时从标签或列标题的括号里读取（`Max pressure (MPa)`），再没有时使用 `defaultUnit`。值和标题的单位不一致时，该步骤保持 `unknown`，不去猜测是哪一个。比较从不自动换算：`450 kPa` 与 `0.42 MPa` 的比较，在单位已知时检查阶段就会拒绝，在读取后才知道单位时结果为 `unknown`，需要用 `convert_unit` 步骤指明用哪个单位比较。

## 例外与反例 {#exceptions}

```json
"exceptions": [
  {"id": "void-form", "kind": "exception", "status": "active", "sinceRevision": 1,
   "when": {"documentText": "VOID"}, "effect": "not_applicable", "note": "Voided forms are not inspected."},
  {"id": "draft-stamp", "kind": "counter_example", "status": "deprecated", "sinceRevision": 1, "deprecatedInRevision": 2,
   "when": {"documentText": "DRAFT"}, "effect": "not_applicable", "note": "Drafts are inspected since revision 2."}
]
```

条件有 `documentText`、某一步的 `status`、某一步的值（`{"step", "op", "value", "unit"}`），以及 `all`、`any`、`not`。效果有 `not_applicable`（运行不提出任何东西并说明原因）、`skip_steps` 和 `needs_review`（所有提议都等待审阅）。已废弃的规则会连同废弃它的版本一起保留，不再参与判断，因此配方的历史能说明某种情况从何时起不再计入。

其他类别的文档（格式不同，或没有角色所要求的 `markers`）在任何步骤运行之前就是 `not_applicable`。

## 模型的判断 {#external}

`type: "external"` 的步骤询问引擎不做决定的事情，例如一条备注是否属于常规情况。引擎从不调用模型。它把问题写进运行记录（`pendingExternal`，附输入及其 `inputsDigest`），在得到回答之前运行处于 `blocked`：

```bash
docsvg recipe plan remarks.recipe.json --doc report.pdf --external answers.json --output run.json
```

```json
[{"stepId": "severity", "capability": "classify-remark", "modelId": "classifier-2026-11", "provider": "your-service",
  "inputsDigest": "sha256:49bb…", "observation": "inferred", "output": "attention"}]
```

回答只用于它所对应的输入（摘要必须一致），必须是声明的类型，并记录模型、回答是在文档中 `observed`（观察到）还是 `inferred`（推断出），以及输出。只有带 `allowInferred` 的步骤才接受推断出的回答。运行记录会保存回答，因此 `docsvg recipe replay run.json remarks.recipe.json --doc report.pdf` 不用重新询问就能重现。在 Rust 中，`ExternalExecutor` 可以在计划过程中作答；新得到的回答会产生新的运行 ID，与沿用已保存回答的运行分开记录。

## 运行、重发与冲突 {#runs}

- 运行 ID 由配方摘要、文档版本、变量和外部回答推导而来：同样的请求就是同一次运行，操作 ID 也相同。要自己命名时使用 `--run-id`。
- 再次应用同一次运行，或在中断后继续，都会发现边车文件里已有的内容，不会重复写入。`--max-operations` 在 N 条后停止，再次运行 `apply` 会从记录的进度继续。
- 如果文档或其显示版本（rendition）变了，或者计划之后有人改过边车文件，应用会拒绝整个计划（`stale_document`、`stale_annotations`）。请重新计划。
- 提议从不覆盖人创建或决定过的内容。针对同一 ID 或同一元素的提议会作为带 `conflictsWith` 的候选放在旁边，等待审阅。
- 试运行既不改源文件也不改边车文件。不带 `--annotations` 做出的计划看不到之后对边车文件的修改；多人编辑同一个边车文件时请指定它。

## 共享配方 {#share}

```bash
docsvg recipe export pump.package.json --output shared.json
```

配方包（`kind: "document-svg/recipe-package"`）把配方和学习它所用的演示分开保存。不带 `--with-demonstrations` 导出时，演示只保留 ID、操作数量以及文档的角色和源文件哈希：文档 ID、文件名、元素 ID、指针坐标和值都不会流出。

**兼容性。** 配方使用 `schemaVersion` 1.x。读取方遇到不认识的字段或步骤类型时会拒绝该配方（`unsupported_step`、`invalid_recipe`），而不是忽略，因为跳过一个条件会改变应用的内容；生成方自己的数据放在 `extensions` 中。更新的次版本会带警告读取，其他主版本会被拒绝。运行记录则相反：1.x 的读取方忽略不认识的字段。能力表中该操作为 `recipes`；MCP 服务器只做检查和计划，应用要通过命令行或绑定完成。

## 衡量效果 {#measure}

```bash
docsvg recipe metrics runs/*.json --expectations expected.json --annotations notes.json
```

完成率（解析了所有必需目标、判定了所有断言的适用运行所占比例）、目标的未解析率、与预期目标对比得出的错误目标和应用到错误目标的次数，以及人修正或拒绝提议的审阅次数。`tests/fixtures/recipe` 为每种情况准备了自制表单：成功、缺少项目、同名的两个候选、不同单位、不同表单类别，以及没有演示过的文档。

## 从代码和代理中使用 {#api}

```js
const { indexDocument, planRecipe, applyRecipe } = require('document-svg')
const documents = { report: await indexDocument('report.pdf'), spec: await indexDocument('spec.xlsx') }
const run = planRecipe(recipe, documents, { annotations: notes })
const { annotations, report } = applyRecipe(run, notes, documents)
```

- **Rust：** `document_svg::sdk::recipe::{validate_value, plan, dry_run, apply, replay, export_package, measure}`，其他文档模型使用 `DocumentAdapter` trait，模型步骤使用 `ExternalExecutor`。
- **Node.js：** `validateRecipe`、`planRecipe`、`dryRunRecipe`、`applyRecipe`、`replayRecipe`、`exportRecipe`、`recipeMetrics`。
- **WebAssembly：** 同样的函数，使用蛇形命名。
- **MCP：** `validate_recipe` 和 `plan_recipe`（试运行），只在服务器的 `--root` 文件夹内。

## 注意事项 {#pitfalls}

> [!WARNING]
> **`ambiguous` 会让运行停下。** 不同标题下有两个 `Discharge pressure` 时，目标是附两个候选的 `ambiguous`；必需项目为 `ambiguous` 或 `missing` 时运行受阻，不提出任何东西。请用 `under`、`page` 或 `within` 缩小目标。

> [!WARNING]
> **计划和应用使用相同的转换选项。** 元素 ID 属于某一个 rendition。docsvg 版本或选项不同会得到另一个 `renditionId`，应用时计划会被视为过期而拒绝。

> [!WARNING]
> **引擎检查的是步骤，而不是结论。** 已计划的运行说明文档写了什么、比较结果如何；上限是否正确，要由确认配方的人判断。

> [!WARNING]
> **外部回答是模型的依据，不是文档的依据。** 标为 `inferred` 的回答不是从页面上读出来的。需要观察结果的地方不要开启 `allowInferred`。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：配方写入的边车文件、选择器和审阅状态。
- [命令行](cli.md)：`docsvg` 的所有子命令。
- [面向 AI 提示词的 SVG](ai.md)：MCP 服务器和其他代理工具。
- [Node.js](node.md)：包含这些函数的 Node.js 包。
