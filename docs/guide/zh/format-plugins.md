# 格式插件

格式插件让 `docsvg` 认识本仓库之外的文件格式：它是一个带清单的文件夹，清单写明格式的名称和读取它的命令。`docsvg` 找到这个文件夹，注册格式，并在转换该格式的文件时运行命令。

它适用于公司内部的格式，或许可证不适合放进本仓库的格式。插件是**不稳定的**功能：需要用 cargo feature `format-plugins` 构建的 `docsvg`，发布的二进制文件和软件包都不包含它；在宣布稳定之前，清单以及与命令之间的约定都可能改变。

> [!WARNING]
> **插件的命令以你的权限运行，没有沙箱。** 加载插件就是在你的文件上运行别人的程序。只加载你信任的插件，并先阅读清单：其中写明了将要运行的程序。

## 开始之前 {#before}

- 带该 feature 构建的 `docsvg`：`cargo build --release --features format-plugins --bin docsvg`。不带它构建的程序没有 `--plugin-dir`，也不读取插件设置。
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
| `formats[].command` | 必需 | 要运行的程序。`./bin/read` 是插件文件夹内的路径（离开该文件夹的路径会被拒绝）；其他写法表示从 `PATH` 中查找的程序。不经过 shell。 |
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
  "trustedProjects": ["/home/me/work/site-a"]
}
```

设置文件夹是 `$DOCSVG_CONFIG_DIR`（如果已设置），否则是 `$XDG_CONFIG_HOME/docsvg`，否则是 `~/.config/docsvg`（Windows 上为 `%APPDATA%\docsvg`）。仅仅放在 `plugins/` 中的插件不会被加载；`"名称": false` 可以关闭一个插件。

**按项目：`.docsvg/settings.json`。** 项目可以在运行 `docsvg` 的文件夹下的 `.docsvg/plugins/<名称>/` 中携带插件，并在 `.docsvg/settings.json` 中启用它们。**只有当你自己的设置文件在 `trustedProjects` 中列出了该项目文件夹时**，才会读取这个文件。克隆一个仓库并在其中运行 `docsvg`，绝不会自动运行仓库里的命令；未受信任的项目的设置会被跳过，并在标准错误中给出一行说明。

同一个名称出现两次时，`--plugin-dir` 优先于你的设置，你的设置优先于项目的设置。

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
1 format(s) matched. A = faithful, B = traced, C = rebuilt; - = unavailable.
```

## 上限 {#limits}

| 对象 | 上限 | 超出时 |
|---|---|---|
| 输入大小 | `--max-input-mib` | `safety limit exceeded`；命令不会启动 |
| 命令的运行时间 | `timeoutSeconds` | 命令被停止；`safety limit exceeded` |
| 标准输出 | 64 MiB | 命令被停止；`safety limit exceeded` |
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
    builder = builder.plugin(plugin)?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` 只读取清单。`Plugin::load` 和 `plugins_in` 加载文件夹时不查看任何设置文件。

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
