# 标注会话

`docsvg session` 把应用或 MCP 宿主在文档查看器周围需要的状态（显示的页面、选区、模型的提议、人的决定、尚未保存的更改）保存为 JSON，只有带类型的命令才能改变它。

在审阅应用、桌面工具或智能体宿主中嵌入查看器时使用它：批准是否仍然有效、版面变化后要再问人什么、现在结束会话会丢失什么，在每个运行时里得到相同的答案。它建立在[锚点与标注](annotations.md)之上，不改变它们。

## 开始之前 {#before}

- `PATH` 中有高于 2.3.0 的 `docsvg`。参见[安装](installation.md#cli)。
- 用 `docsvg manifest` 描述的文档（参见[描述文档](annotations.md#manifest)），或 `indexDocument` 返回的 JSON。
- 认证由宿主负责：会话只保存宿主授予的权限，不保存凭据。

## 打开会话 {#open}

```bash
docsvg manifest drawing.pdf --output anchors/drawing --document-id drawing
docsvg session open --manifest anchors/drawing/manifest.json \
  --session-id s-1 --level review --allow-output annotations \
  --annotations notes.json --expires-at 2026-12-12T18:00:00Z --output s-1.json
docsvg session replay s-1.json commands.json \
  --manifest anchors/drawing/manifest.json --output s-1.json
```

`s-1.json` 就是会话，保存在应用保存状态的地方。`replay` 按顺序应用一个命令 JSON 数组，每个命令输出一个结果；`apply` 只接受一个命令。有命令被拒绝时退出码为 1，但已应用命令后的会话仍会写出。

```json
{
  "schemaVersion": "1.0", "requestId": "r-3", "sessionId": "s-1", "documentId": "drawing",
  "type": "approve", "annotationId": "valve-note",
  "expectedRevision": 1, "expectedDisplayRevision": "sha256:ddfc1a04…",
  "actor": { "id": "k.sato", "kind": "person" }, "at": "2026-12-12T10:02:00Z"
}
```

## 命令与结果 {#commands}

| 命令 | 作用 | 返回的事件 |
|---|---|---|
| `read` | 当前状态；会话关闭后仍可用 | `sessionRead` |
| `view` | 显示的页面、CSS 尺寸、设备像素比和旋转 | `viewChanged` |
| `select` | 选择器，或在视图中画出的 `region`，以页面点保存 | `selectionChanged` |
| `propose` | 未决定的提议，合并时不覆盖人做的或已决定的内容 | `proposalChanged` |
| `edit` | 添加、修改或 `remove` 标注 | `proposalChanged` |
| `approve`、`reject` | 人的决定，以及做决定时的依据 | `decisionMade` |
| `save`、`confirmSave` | 请宿主保存；宿主告知已保存的修订号 | `saveRequested`、`saved` |
| `export` | 获准时导出 `annotations`、`decisions`、`jsonl`、`w3c`、`coco` 或 `yolo` | `exported` |
| `renew`、`sourceRevised`、`end`、`expire` | 宿主管理的生命周期 | `permissionsChanged`、`sourceRevised`、`sessionEnded`、`sessionExpired` |

每个结果都是 `applied`、`duplicate`，或带代码的 `rejected`。被拒绝的命令不改变任何东西，并返回 `commandRejected` 事件：

| 代码 | 含义 |
|---|---|
| `stale_revision` | `expectedRevision` 不是当前标注修订号：别的人或宿主先改了。重新读取后再决定。 |
| `display_mismatch` | 命令是在另一个版面上做的，或传入的文档是另一个版面。 |
| `revision_required` | 更改没有 `expectedRevision` 或 `expectedDisplayRevision`。 |
| `request_conflict` | 请求 ID 已用于另一个命令。同一命令重发是 `duplicate`，返回第一次的事件。 |
| `session_mismatch`、`document_mismatch` | 发给了别的会话或文档；会话被重建时消息会说明。 |
| `permission_denied`、`page_out_of_range`、`output_not_allowed` | 未获授权。 |
| `session_closed`、`session_expired` | 已结束、被取代或超过 `expiresAt`。 |
| `target_unresolved`、`document_required`、`not_found`、`invalid_annotation`、`invalid_command`、`unsupported_version` | 无法检查，或格式不对。 |

JSON Schema 为 `schemas/1.0/session.schema.json`、`command.schema.json` 和 `event.schema.json`。`docsvg session validate file.json` 可以检查其中任何一种。

## 源、显示与标注修订 {#identities}

```bash
docsvg session identity --manifest anchors/drawing/manifest.json
```

| 标识 | 字段 | 何时变化 |
|---|---|---|
| 源 | `sourceSha256` | 字节变化时。 |
| 显示 | `displayRevision` | 版面变化时：页面尺寸、页面文本，或任一元素的 ID、边框、文本或可见性。 |
| 标注 | `annotations.revision` | 标注集合变化时。 |

显示修订不包含转换器版本和选项：更新的 docsvg 画出相同版面仍是同一显示，同一版本下表格行移动了就不是。缩放、设备像素比和旋转页面属于视图状态；在其中任何一种下画出的区域都以页面点保存，选中相同的元素。

## 权限 {#permissions}

| `--level` | 允许 |
|---|---|
| `read-only` | `read`、`view`、`export` |
| `select-only` | 另加 `select` |
| `review` | 另加 `propose`、`approve`、`reject`、`save`、`confirmSave` |
| `edit` | 另加 `edit` |

`--page` 限定页面（默认全部），`--allow-output` 列出 `export` 可写出的内容；未授权的不会导出。运行中的会话只能用 `renew` 缩小权限，扩大权限需要新会话。

## 版面变化时 {#layouts}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg session reopen s-1.json --manifest anchors/v2/manifest.json \
  --session-id s-2 --level review --output s-2.json
```

```text
s-2 on another display; 3 decision(s) kept, 0 in force
specify again on this display: p-110-rect, p-110-cell, p-85
```

`reopen` 在重新加载或重新转换后，在文档上重建会话。同一显示下，决定保持有效，未保存的更改也会带过去。在另一个显示上，任何决定都不生效：所有决定作为在何处批准了什么的记录保留，已决定的标注回到 `needs_review`，`respecify` 列出每一项原来的依据文本以及其选择器现在指向哪里，等人确认。在旧显示上未保存的更改不会应用，而是保留在 `recovered` 中。回到最初的显示重建，会原样恢复其决定。

`tests/fixtures/sdk-session` 中的测试数据说明了原因：在版面 B 中表格行移动了，在“Inlet pressure 110 kPa”上批准的矩形仍在页面上，却什么也没覆盖。

## 保存与结束 {#save}

`save` 返回 `saveRequested`：标注集合以及自 `baseRevision` 以来未保存的内容。只有当已保存的修订仍是 `baseRevision` 时才一次性保存，然后用 `confirmSave` 发送已保存的修订号。`end`、过期和 `sourceRevised` 会返回仍未保存的内容（每项更改前后的标注和每个决定），人做的事不会被悄悄丢掉。

## 从代码和智能体使用 {#api}

```js
const { indexDocument, openSession, applySessionCommand, reopenSession } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
let session = openSession(document, { sessionId: 's-1', permissions: { level: 'review', outputs: ['annotations'] } })
const { session: next, outcome } = applySessionCommand(session, command, document)
```

- **Rust：** `document_svg::sdk::session::DocumentSession`（`open`、`apply`、`reopen`、`unsaved`）、`reduce` 和 `replay`。
- **Node.js：** `sessionIdentity`、`openSession`、`applySessionCommand`、`replaySession`、`reopenSession`、`validateSession`。
- **WebAssembly：** 同样的函数，使用蛇形命名，在 `index_document` 之后使用。
- **MCP：** `read_session` 和 `validate_session` 读取并检查会话，在副本上试运行命令；不写入任何东西。
- **Python：** 未公开；请运行 `docsvg session`。

## 没有 MCP Apps、原生构建或网络时 {#fallbacks}

- **不支持 MCP Apps 的 MCP 宿主：** 会话工具以文本和 JSON 回答。会话由宿主保存，用上面任一运行时应用命令。
- **没有原生构建：** WebAssembly 构建在页面中运行同一个 reducer，文档从字节建立索引。
- **没有网络：** 会话不需要网络。时间来自命令，而不是时钟。

## 常见问题 {#pitfalls}

> [!WARNING]
> **rendition ID 变了不代表版面变了，没变也不代表版面相同。** 请比较 `displayRevision`。

> [!WARNING]
> **仍能解析的矩形可能覆盖了别的东西。** 版面变化后，请让人确认 `respecify` 中的每一项，不要把 `check` 复制进标注。

> [!WARNING]
> **保留 reducer 返回的会话。** 对旧副本应用命令会被视为过期而拒绝，或作为重复处理，绝不会被合并。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：选择器、旁注文件和重新锚定。
- [命令行](cli.md)：`docsvg` 的所有子命令。
- [Node.js](node.md)：包含这些函数的包。
- [面向 AI 提示词的 SVG](ai.md)：MCP 服务器及其工具。
