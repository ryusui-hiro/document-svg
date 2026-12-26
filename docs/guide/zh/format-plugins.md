# 格式插件

格式插件让 `docsvg` 认识本仓库之外的文件格式：它是一个带清单的文件夹，清单写明格式的名称和读取它的命令。`docsvg` 找到这个文件夹，注册格式，并在转换该格式的文件时运行命令。

它适用于公司内部的格式，或许可证不适合放进本仓库的格式。插件是**不稳定的**功能：在宣布稳定之前，清单以及与命令之间的约定都可能改变。发布版的 `docsvg` 二进制文件可以加载插件；从源码构建的 `docsvg` 需要 cargo feature `format-plugins`，Node、Python 和浏览器软件包不支持插件。组织可以在自己的机器上限制插件，见[面向管理员](#enterprise)。

> [!WARNING]
> **插件的命令以你的权限运行，没有沙箱。** 加载插件就是在你的文件上运行别人的程序。只加载你信任的插件，并先阅读清单：其中写明了将要运行的程序。

## 开始之前 {#before}

- 能加载插件的 `docsvg`：发布版的二进制文件，或带该 feature 构建的程序（`cargo build --release --features format-plugins --bin docsvg`、`cargo install document-svg --locked --features format-plugins`）。不带该 feature 构建的程序没有 `--plugin-dir`，也没有 `docsvg plugins`，并且不读取插件设置。运行 `docsvg plugins` 就能知道你用的是哪一种。
- 插件的命令所需要的东西。示例插件需要 Python 3。
- 如果想用 Rust 代码而不是命令来注册格式，请参见[放在仓库之外的格式](contributing-format.md#external)。

## 试用示例插件 {#quick}

仓库的 `examples/plugins/points-format/` 中有一个小插件。它读取由 `x y` 数对组成的文本文件，把每一对画成一个点。

```bash
cargo build --release --features format-plugins --bin docsvg
printf '20 20\n100 80\n180 150\n' > demo.points
target/release/docsvg demo.points --output demo-out --plugin-dir examples/plugins/points-format
```

```text
converted Points 1 page(s) to demo-out in 41 ms
```

和其他格式一样，`demo-out/` 中有 `page-0001.svg` 和 `conversion.json`。报告中的 `source_format` 是 `points-format:points`：插件名、冒号和格式的 ID。

## 插件文件夹 {#folder}

```text
points-format/
├── .docsvg-plugin/
│   └── plugin.json
└── convert.py
```

清单是 `.docsvg-plugin/plugin.json`，`.docsvg-plugin/` 中只放这一个文件。其他内容（命令的脚本或二进制文件）放在插件文件夹的根目录下。

```json
{
  "name": "points-format",
  "version": "0.1.0",
  "description": "Draws a text file of `x y` pairs as dots.",
  "formats": [
    {
      "id": "points",
      "name": "Points",
      "extensions": ["points"],
      "command": "python3",
      "args": ["${DOCSVG_PLUGIN_ROOT}/convert.py", "${DOCSVG_INPUT}"],
      "timeoutSeconds": 30
    }
  ]
}
```

| 键 | 是否必需 | 含义 |
|---|---|---|
| `name` | 必需 | 插件名：小写字母、数字和连字符。它出现在每个格式 ID 之前（`points-format:points`），也是在设置文件中启用插件时使用的名字。 |
| `version`、`description` | 可选 | 显示在 `docsvg formats` 和错误信息中。 |
| `formats[].id` | 必需 | 格式在插件内的 ID：小写字母、数字和连字符。 |
| `formats[].name` | 必需 | 给人看的名称：出现在报告、`data-source-format` 和信息中。 |
| `formats[].extensions` | 必需 | 不带点的扩展名。空列表表示这个格式只能用 `--format` 指定。 |
| `formats[].command` | 必需 | 要运行的程序。`python3` 这样只有名称的写法从 `PATH` 中查找，绝对路径就是那个程序。其他路径（`./bin/read`、`bin/read`）取自插件文件夹；直接或通过链接离开该文件夹的路径会被拒绝。不经过 shell。 |
| `formats[].args` | 可选 | 参数。`${DOCSVG_PLUGIN_ROOT}` 和 `${DOCSVG_INPUT}` 会被替换；如果没有任何参数包含 `${DOCSVG_INPUT}`，输入路径会作为最后一个参数追加。 |
| `formats[].timeoutSeconds` | 可选 | 命令可以运行的秒数：1 到 600，省略时为 60。 |

`docsvg` 不认识的键会被忽略，因此为更新版本编写的清单也能加载。

## 命令要做什么 {#command}

`docsvg` 直接启动命令，工作目录是插件文件夹，标准输入已关闭，然后等待它结束。

| 它收到的内容 | |
|---|---|
| 参数 | 与清单中列出的一致，`${DOCSVG_INPUT}` 被替换为输入文件的绝对路径。 |
| `DOCSVG_PLUGIN_ROOT` | 插件文件夹的绝对路径。 |
| `DOCSVG_INPUT` | 输入文件的绝对路径。命令自己读取它。 |
| `DOCSVG_PROTOCOL` | `1`。 |
| `DOCSVG_MAX_PAGES` | 本次运行的页数上限（`--max-pages`）。 |
| `DOCSVG_MAX_OUTPUT_BYTES` | 可以写到标准输出的字节数。 |

它向标准输出写一个 JSON 对象，并以状态码 0 退出，作为回答：

```json
{
  "protocol": 1,
  "pages": [
    { "svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\">…</svg>" }
  ],
  "warnings": ["line 4 is not an `x y` pair"]
}
```

- `protocol` 必须是 `1`。
- `pages` 按顺序为每一页放一个 SVG 文档。
- `warnings` 可选：读取器省略或无法读取的内容，会写入报告。

要报告失败，请把原因写到标准错误，并以其他状态码退出。`docsvg` 会让转换失败，并显示所写内容的前 2,000 个字符。

每一页在写出之前都要经过与 `.svg` 输入相同的读取器，因此适用同样的规则：脚本等活动内容会被拒绝，该读取器不绘制的内容不会被绘制。插件得到的保真度与 `docsvg drawing.svg` 相同，而不是原样透传。需要完整页面模型的读取器应改用 Rust 编写（[放在仓库之外的格式](contributing-format.md#external)）。

## 加载插件 {#load}

除非你要求，否则什么都不会加载。有三种方式。

**仅本次运行：`--plugin-dir`。** 传入插件文件夹，或其直接子文件夹是插件的文件夹。需要多个时重复该选项。

```bash
docsvg demo.points --output out --plugin-dir ./points-format
docsvg demo.points --output out --plugin-dir ./all-my-plugins
```

**每次运行：你的设置文件。** 把插件放在设置文件夹的 `plugins/<名称>/` 中，并在同一文件夹的 `settings.json` 里按名称启用：

```json
{
  "enabledPlugins": { "points-format": true },
  "trustedProjects": ["/srv/work/site-a"]
}
```

设置文件夹是 `$DOCSVG_CONFIG_DIR`（如果已设置），否则是 `$XDG_CONFIG_HOME/docsvg`，否则是 `~/.config/docsvg`（Windows 上为 `%APPDATA%\docsvg`）。仅仅放在 `plugins/` 中的插件不会被加载；`"名称": false` 可以关闭一个插件。

**按项目：`.docsvg/settings.json`。** 项目可以在运行 `docsvg` 的文件夹下的 `.docsvg/plugins/<名称>/` 中携带插件，并在 `.docsvg/settings.json` 中启用它们。**只有当你自己的设置文件在 `trustedProjects` 中列出了该项目文件夹时**，才会读取这个文件。克隆一个仓库并在其中运行 `docsvg`，绝不会自动运行仓库里的命令；未受信任的项目的设置会被跳过，并在标准错误中给出一行说明。

同一个名称出现两次时，`--plugin-dir` 优先于你的设置，你的设置优先于项目的设置。在有[托管策略](#enterprise)的机器上，该策略优先于这三者。结果可以用 `docsvg plugins` 查看，见[查看加载了什么以及原因](#plugins-command)。

## 哪些文件交给插件 {#detection}

插件不能从内置格式那里抢走文件。先运行内置的文件名和扩展名检查；只有它们都没有决定时，才查找插件的扩展名；之后才是内置的内容识别。

如果插件注册了以下内容，加载会在运行任何命令之前失败：

- 内置格式使用的扩展名，例如 `.pdf`、`.xml` 或 `.json`；
- 另一个已加载的插件注册的扩展名。

对于没有扩展名的文件，或扩展名属于内置格式的文件，请直接指定格式：

```bash
docsvg survey.xml --output out --plugin-dir ./points-format --format points-format:points
```

## 列出格式 {#formats}

`docsvg formats` 会在内置格式之后列出已加载插件的格式，并标记为 `plugin`。没有插件时，它的输出与以往相同。

```bash
docsvg formats points --plugin-dir examples/plugins
```

```text
.points  |  to SVG: plugin  |  from SVG: -  |  plugin points-format 0.1.0 (points-format:points, Points)
1 format(s) matched. A = drawn, B = traced, C = rebuilt, D = summary only; - = unavailable.
```

## 查看加载了什么以及原因 {#plugins-command}

`docsvg plugins` 列出它能找到的所有插件：`--plugin-dir` 指定的、设置文件提到名称的，以及仅仅放在 `plugins/` 文件夹里的。对每一个插件，它说明转换时是否会加载，以及原因。它不运行任何东西。

```bash
docsvg plugins --plugin-dir examples/plugins
```

```text
Managed policy: none (/etc/docsvg/managed-settings.json does not exist)
Plugins:
  points-format 0.1.0  |  enabled  |  plugin-dir
    loaded for this run by --plugin-dir examples/plugins
    folder: /srv/work/document-svg/examples/plugins/points-format
    manifest sha256: 42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee
    folder sha256: fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a
    formats: points-format:points (.points)
```

每个插件第一行的最后一个词是原因。`docsvg plugins --json` 为程序输出同一份列表，原因在 `reason` 中，说明的句子在 `detail` 中。

| 原因 | 是否加载 | 含义 |
|---|---|---|
| `plugin-dir` | 是 | 本次运行用 `--plugin-dir` 指定。 |
| `user-settings` | 是 | 在你的 `settings.json` 中启用。 |
| `project-settings` | 是 | 在你信任的项目的 `.docsvg/settings.json` 中启用。 |
| `not-enabled` | 否 | 存在于 `plugins/` 文件夹中，但没有设置文件启用它。 |
| `disabled-in-user-settings`、`disabled-in-project-settings` | 否 | 在该文件中设为 `false`。 |
| `untrusted-project` | 否 | 项目的文件启用了它，但你的设置的 `trustedProjects` 中没有这个项目。 |
| `replaced-by-plugin-dir` | 否 | `--plugin-dir` 提供了同名插件，使用的是那一个。 |
| `missing`、`invalid-manifest`、`name-mismatch`、`invalid-name` | 否 | 已启用，但文件夹或清单不可用。转换会以同样的消息停止。 |
| `managed-plugins-disabled`、`managed-blocked`、`managed-not-allowed`、`managed-pin-mismatch`、`managed-plugin-dir-not-allowed`、`managed-project-settings-not-allowed` | 否 | [托管策略](#enterprise)拒绝了它。 |
| `managed-policy-invalid` | 否 | 托管设置文件无法读取，因此什么都不加载。 |

## 面向管理员：托管策略（Enterprise） {#enterprise}

组织可以用一个**托管设置文件**决定在自己的机器上允许插件做什么，思路与 Claude Code 的托管设置（managed settings）相同。它的值优先于用户的设置、项目的设置、`--plugin-dir` 和插件的清单。这些都不能放宽它。

| 系统 | 文件 |
|---|---|
| Linux | `/etc/docsvg/managed-settings.json` |
| macOS | `/Library/Application Support/docsvg/managed-settings.json` |
| Windows | `C:\ProgramData\docsvg\managed-settings.json`；该文件不存在时为 `%ProgramData%\docsvg\managed-settings.json` |

创建文件夹和文件时，请确保只有管理员可以写入（在 Linux 上由 `root` 拥有，权限为 `0644`）。`docsvg` 不检查文件的所有者。没有该文件的机器没有策略，插件的行为如本页其余部分所述。

```json
{
  "plugins": {
    "enabled": true,
    "allowedPlugins": [
      "points-format",
      { "name": "acme-formats", "version": "1.4.0", "folderSha256": "fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a" }
    ],
    "blockedPlugins": ["old-reader"],
    "allowPluginDir": false,
    "allowProjectSettings": false,
    "maxTimeoutSeconds": 30,
    "maxOutputBytes": 8388608,
    "auditLog": "/var/log/docsvg/plugins.jsonl"
  }
}
```

| 键 | 不写时 | 作用 |
|---|---|---|
| `plugins.enabled` | `true` | 设为 `false` 时不加载任何插件：既不从设置文件加载，也不从 `--plugin-dir` 加载。 |
| `plugins.allowedPlugins` | 所有插件 | 只加载列出的插件。条目可以是名称，也可以是带 `name` 以及可选的 `version`、`sha256`、`folderSha256` 的对象；写了它们之后，只有清单中的 `version`、`plugin.json` 的 SHA-256 以及整个文件夹的哈希都与之相同的那一份才会加载（见[固定一个插件](#pin)）。同一名称的多个条目是可选其一的关系。空列表不允许任何插件。 |
| `plugins.blockedPlugins` | 无 | 永不加载的名称。同时出现在两个列表中的名称会被拒绝。 |
| `plugins.allowPluginDir` | `true` | 设为 `false` 时拒绝 `--plugin-dir`。 |
| `plugins.allowProjectSettings` | `true` | 设为 `false` 时忽略所有项目的 `.docsvg/settings.json`，无论是否受信任。 |
| `plugins.maxTimeoutSeconds` | 600 | 插件命令可以运行的最长时间（1 到 600 秒）。清单的 `timeoutSeconds` 只有在更短时才起作用。 |
| `plugins.maxOutputBytes` | 64 MiB | 命令可以写到标准输出的最大字节数。它只能降低内置的上限。 |
| `plugins.auditLog` | 不记录 | 绝对路径。每次运行插件的命令，都会向这个文件追加一行。 |

**优先顺序**（从高到低）：

1. 托管策略
2. `--plugin-dir`
3. 你的 `settings.json`
4. 受信任项目的 `.docsvg/settings.json`

两个设置文件都没有可以改变策略的键：`settings.json` 中的 `plugins` 对象会被忽略，系统文件夹以外任何地方名为 `managed-settings.json` 的文件都不会被读取。

**策略拒绝某个插件时。** 设置文件启用的插件会被排除，标准错误上的 `note:` 说明是哪个键拒绝了它，运行会用剩下的插件继续。被策略拒绝的 `--plugin-dir` 会以错误停止运行，因为用户点名要求了那个插件。

**无法理解的文件会限制一切。** 托管设置文件存在，但无法读取、不是 JSON、某个值的类型不对，或者 `plugins` 里有这个 `docsvg` 不认识的键时，不加载任何插件。凡是要求插件的运行，都会以指明文件和键的错误停止。不要求插件的运行照常转换。`plugins` *之外*的未知键会被忽略，以便以后的版本添加新的部分。

### 固定一个插件 {#pin}

`docsvg plugins` 会为每个插件输出两个哈希。把要用的那个写进 `allowedPlugins` 的条目。

| 键 | 输出中的名称 | 覆盖范围 |
|---|---|---|
| `folderSha256` | `folder sha256` | 插件文件夹中的所有文件：清单、脚本、数据。**请使用这一个。** |
| `sha256` | `manifest sha256` | 仅 `plugin.json`：程序、参数、扩展名。旁边的脚本改变后仍会加载。 |

加载插件时会检查文件夹的哈希，每次运行命令之前还会再检查一次。只要有文件被修改、增加或删除，命令就不会启动。不使用 `docsvg` 计算该值时，在插件文件夹中运行（在 macOS 上用 `shasum -a 256` 代替 `sha256sum`）：

```bash
find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
```

- **无法固定的文件夹**：含有符号链接、设备或套接字；名称中有反斜杠或控制字符；文件和文件夹超过 10,000 个；总大小超过 256 MiB。`docsvg plugins` 会说明是哪一种。此时，条目中带有 `folderSha256` 的插件不会加载。
- **向自己的文件夹写入的命令**会使固定的值不再相符。Python 脚本导入旁边的模块时会生成 `__pycache__`：请把文件夹设为只读，或给 Python 加上 `-B`。
- **哈希不包括**：文件夹之外的程序和文件（例如已安装的 `python3`）、文件权限、空文件夹。
- **在检查之后、命令启动之前发生的修改**无法发现。请把固定的插件放在用户无法写入的文件夹中，并把 `allowPluginDir` 设为 `false`。
- 不认识这个键的旧版 `docsvg` 会把整个策略视为无法理解，不加载任何插件。请先更新 `docsvg`。

> [!WARNING]
> **策略约束的是 `docsvg` 命令，它不是沙箱。** 被允许的插件仍然以用户的权限运行。能够运行其他程序（例如自己构建的 `docsvg`）的用户不受这个文件约束。这方面请使用操作系统的控制手段。

变量 `DOCSVG_MANAGED_SETTINGS_FILE` 只有调试构建才会读取，用于 `docsvg` 自己的测试。发布的二进制文件会忽略它；不要通过它部署策略。在 Rust 中，`PluginSources::managed_settings` 指定该文件，`PluginSources::from_environment` 使用系统位置。

### 审计日志 {#audit}

设置了 `plugins.auditLog` 后，每次运行插件的命令都会追加一行 JSON 对象：

```json
{"time":"2026-12-21T11:51:29Z","event":"plugin-run","plugin":"points-format","version":"0.1.0","manifestSha256":"42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee","folderSha256":null,"format":"points-format:points","input":"/srv/work/demo.points","outcome":"ok","exitCode":0,"durationMs":25,"pages":1,"limit":null}
```

| 字段 | 内容 |
|---|---|
| `time` | 运行结束的时间（UTC）。 |
| `event` | `plugin-run`。 |
| `plugin`、`version`、`manifestSha256` | 插件、清单中的版本（没有时为 `null`）以及清单的 SHA-256。 |
| `folderSha256` | 策略为该插件固定的文件夹哈希；没有固定时为 `null`。只有文件夹与该值相符时命令才会运行。 |
| `format` | 格式 ID（`插件名:格式ID`）。 |
| `input` | 输入文件的绝对路径。 |
| `outcome` | `ok`；`failed`（退出状态不为 0，或崩溃）；`limit`（被某个上限停止）；`invalid-output`（回答不是约定的 JSON，或某一页被拒绝）；`not-started`（命令无法启动，或文件夹已与固定的哈希不符）。 |
| `exitCode` | 退出状态；命令被停止或从未启动时为 `null`。 |
| `durationMs` | 运行耗时。 |
| `pages` | 接受的页数。 |
| `limit` | `outcome` 为 `limit` 时是 `timeout`、`output-bytes`、`pages` 或 `page-size`；否则为 `null`。 |

这一行不包含输入文件的内容，也不包含命令写到标准输出或标准错误的任何内容。

文件在命令启动之前打开。无法打开时（文件夹不存在，或用户无权写入），命令不会启动，运行失败。因此运行 `docsvg` 的用户需要能够向该文件追加内容，这也意味着他们可以修改它；需要防篡改时，请用操作系统的手段把它设为只能追加，或转发到日志收集系统。

没有策略时，`--verbose` 也会把同样的一行输出到本次运行的标准错误：

```bash
docsvg demo.points --output out --plugin-dir ./points-format --verbose
```

## 上限 {#limits}

| 对象 | 上限 | 超出时 |
|---|---|---|
| 输入大小 | `--max-input-mib` | `safety limit exceeded`；命令不会启动 |
| 命令的运行时间 | `timeoutSeconds`；托管策略的 `maxTimeoutSeconds` 更短时以它为准 | 命令被停止；`safety limit exceeded` |
| 标准输出 | 64 MiB；托管策略的 `maxOutputBytes` 更小时以它为准 | 命令被停止；`safety limit exceeded` |
| 页数 | `--max-pages` | `safety limit exceeded` |
| 每一页 | 与 `.svg` 输入相同的检查 | `invalid input` |
| 非 0 的退出状态或崩溃 | | 带有标准错误开头部分的错误 |

失败的转换不会留下任何东西：输出文件夹不会被创建。

`docsvg` 会停止它启动的命令。它不追踪该命令启动的其他进程，但也绝不会等待它们。命令在运行期间做的事情（打开的文件、使用的网络）不受限制。

## 在 Rust 中使用 {#rust}

启用该 feature 后，库也可以加载同样的文件夹：

```rust
use document_svg::plugin::{Converter, PluginSources, load_plugins};

let loaded = load_plugins(&PluginSources::from_environment(vec!["./points-format".into()]))?;
let mut builder = Converter::builder();
for plugin in &loaded.plugins {
    builder = builder.plugin_with_limits(plugin, loaded.policy.limits())?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` 只读取清单，并应用这台机器的托管策略；`loaded.policy` 带有策略的上限和审计日志（`ConverterBuilder::plugin_with` 接受一个 `AuditLog`）。`survey_plugins` 返回 `docsvg plugins` 输出的内容。`Plugin::load` 和 `plugins_in` 加载文件夹时不查看任何设置文件或策略。

## 插件不适用的地方 {#scope}

- `docsvg mcp`、`docsvg library add`、`docsvg prompt` 等子命令只用内置格式转换。
- Node、Python 和浏览器的软件包不支持插件。
- 插件把文件读成 SVG。`docsvg reverse` 没有插件。

## 注意事项 {#pitfalls}

> [!WARNING]
> **向标准输出写入其他内容。** JSON 之前的一条调试 `print` 会让回答无法读取。请把诊断信息写到标准错误。

> [!WARNING]
> **命令中的相对路径。** 命令在插件文件夹中运行，而不是在启动 `docsvg` 的位置。请使用传入的输入绝对路径，自己的文件则使用 `${DOCSVG_PLUGIN_ROOT}`。

> [!WARNING]
> **没有上限的读取。** `--max-input-mib` 在命令启动之前检查，但命令内部的循环和内存由命令自己负责。请像[每个读取器都要执行的上限](contributing-format.md#limits)对内置读取器的说明那样，限制读取的量。

> [!WARNING]
> **以为可以覆盖扩展名。** 读取 `.xml` 的插件无法加载。请给文件换一个扩展名，或使用 `--format`。

## 相关页面 {#related}

- [添加一种格式](contributing-format.md): 向仓库添加读取器，或从 Rust 注册读取器。
- [使用命令行](cli.md): `docsvg` 的全部选项。
- [转换报告](reports.md): `conversion.json` 中有什么。
