# 模块地图

本页按所属的转换阶段分组，列出 `src/` 的每一个顶层条目、它的用途以及从哪里开始阅读。

## 开始之前 {#before}

- 先阅读[架构](architecture.md)：本页指出其中每个方框背后的代码。
- 仓库的克隆，以便在编辑器中打开下面的路径。
- 如果想在本页旁边以 rustdoc 查看公共 API，请运行 `cargo doc --open`。

## 目录树一览 {#overview}

```text
src/
├── lib.rs  main.rs  convert.rs  error.rs     entry points, detection, dispatch, errors
├── plugin.rs  plugin/                        formats registered from outside the repository, plugin folders
├── ir.rs  svg.rs  svg/  svgz.rs              the page model and the SVG writer and reader
├── pdf.rs  pdf/  pdf_base14.rs               PDF
├── ooxml/  document/  drawio/  diagram/       Office, ~200 document and data formats, diagrams
├── cad/  geospatial/  metafile/               CAD, CAM, 3D, simulation, GIS, EMF and WMF
├── chart/  table/  math/  qr/                 shared renderers: charts, tables, formulas, codes
├── vectorize/  jpeg2000.rs  local_resource.rs raster tracing and shared helpers
└── transform/  reverse/  code/  web/  library.rs  after conversion: tidy, go back, code, web, keep
    prompt.rs  check.rs  mcp.rs  mcp/  mcp_cli.rs  for AI: prompt pages, check SVG, MCP server and its transports
    sdk/  sdk_cli.rs  recipe_cli.rs           anchors, annotations and inspection recipes
    sdk/grounding/  grounding_cli.rs          grounded answers checked against documents
    sdk/compare.rs  compare_cli.rs            several models' annotations compared by place
    sdk/remarks.rs  remarks_cli.rs            meeting recording remarks placed by frames and quotes
    binding/  binding_cli.rs                  绑定到图纸元素的现场观测
    robotlog/  robotlog_cli.rs                robot recordings read as video, findings placed on a plan
    deck/  deck_cli.rs                        approval decks checked page by page
    workspace/  workspace_cli.rs              a visual workspace for reasoning with geometry
    simtest/  simtest_cli.rs                  simulation test contracts from a drawing
    counterexample/  counterexample_cli.rs    counterexample scenarios varied from a drawing
    failure/  failure_cli.rs                  hypotheses about a failed run, tried in simulation
    demonstration/  demonstration_cli.rs      draft work cards from a recorded demonstration
    scout/  scout_cli.rs                      looks for conversion defects in public files
    fwtrace/  fwtrace_cli.rs                  drawing elements linked to firmware traces
    kernel_eval/  kernel_eval_cli.rs          geometry kernel quality against cost
    goal/  goal_cli.rs                        improvement goals and scorecards for long runs
    action_sketch/  sketch_cli.rs             action sketches for robot policies
    work_ir/  work_cli.rs                     work plans for drawing and capture machines
    workcard/  workcard_cli.rs                robot work cards with evidence from documents
```

每个读取器位于其所属格式族的文件夹中，并公开一个 `convert` 函数，[添加一种格式](contributing-format.md#entry)逐步讲解了它。

## 入口 {#entry}

| 路径 | 用途 | 从这里开始阅读 |
|---|---|---|
| `src/lib.rs` | 公共 API：Rust 调用方和绑定可以使用的内容 | `pub use` 行 |
| `src/main.rs` | `docsvg` 命令行：参数、子命令、退出码 | `Cli` 结构体 |
| `src/convert.rs` | `ConvertOptions`、`SourceFormat::detect`、从格式到读取器的分发、`PageSink`、`convert_path`、`convert_bytes`、`read_limited_file` | `convert_path` |
| `src/error.rs` | `Error` 以及每个变体输出的消息前缀 | `impl Display for Error` |
| `src/plugin.rs` | `Converter`、`ExternalFormat`、`FormatId`、`BoundedInput`、`PageOutput`：从仓库之外注册的格式（feature `format-plugins`，不稳定） | `Converter::detect` |
| `src/plugin/` | 插件文件夹：`manifest.rs` 读取 `.docsvg-plugin/plugin.json` 并把命令的回答变成页面，`command.rs` 在超时和输出上限内运行命令，`settings.rs` 决定用户要求了哪些插件，`policy.rs` 读取管理员的托管设置文件（其策略优先于用户和项目的设置），`folder.rs` 为固定插件的策略计算插件文件夹的哈希，`audit.rs` 为命令的每次运行写一行 | `settings.rs` 中的 `load_plugins` |

## 页面模型与 SVG {#model}

| 路径 | 用途 | 从这里开始阅读 |
|---|---|---|
| `src/ir.rs` | `Page`、`Node`、`Paint`、`Stroke` 以及每个读取器构建的模型的其余部分 | `pub struct Page` |
| `src/picture_contents.rs` | 嵌入图片可以带进页面的内容：只保留会画出来的部分，去掉图片之后的数据、很大的元数据和 SVG 图片里的脚本，并给出警告 | `clean` |
| `src/svg.rs` | `write_page` 和 `SvgOptions`：唯一写出 SVG 文本的地方 | `pub fn write_page` |
| `src/svg/` | 读回 SVG（`reader.rs`）、颜色和几何，供 `reverse` 和 `transform` 使用 | `reader.rs` |
| `src/svgz.rs` | gzip 压缩的 `.svgz` 的读取和写出 | `encoder` |

## 读取器 {#readers}

| 路径 | 读取什么 |
|---|---|
| `src/pdf.rs`、`src/pdf/`、`src/pdf_base14.rs` | PDF：内容流、字体、图像、注释；14 种标准字体的字宽 |
| `src/ooxml/` | PowerPoint、Excel 和 Word，包括旧版 `.xls` 和二进制 `.xlsb`；ZIP 包读取器 `package.rs` |
| `src/document/` | 约 200 种较小的格式：HTML、EPUB、数据和配置文件、BPMN、科学和医学格式 |
| `src/drawio/` | draw.io 图表及其形状、标签、连线和形状库 |
| `src/fabrication/` | `docsvg fabricate`：以真实单位提取 SVG 或 DXF 的闭合轮廓并检查，按记录的操作挤出为带通孔的板，写出 STL、OBJ、DXF 和预览，并读回检查 |
| `src/spatial/` | `docsvg spatial`：用控制点或声明的单位和比例把 SVG 或 DXF 平面图标定为米，按 ID、分组或图层选出区域，栅格化为 Nav2 占用栅格地图（PGM 与 map_server YAML）、禁行掩码和区域文件，并用独立的读取器读回；`plan.rs` 把测量点与写出的地图比较，`update.rs` 根据已接受的差异提出新地图 |
| `src/spatial_cli.rs` | `docsvg spatial` 子命令（`map`、`verify`、`locate`、`overlay`、`update`、`schema`） |
| `src/robotlog/` | `docsvg robotlog`：不需要 ROS 读取 ROS 2 录制。`mcap.rs` 读取容器（数据块、压缩、校验和，一次通读并计算 SHA-256），`cdr.rs` 读取五种消息，`mod.rs` 负责时钟选择、带时间差的帧和位姿，`findings.rs` 把模型的发现放到已标定的图纸上，`deviations.rs` 处理激光确认的与图纸的差异 |
| `src/robotlog_cli.rs` | `docsvg robotlog` 子命令（`topics`、`read`、`findings`、`deviations`、`schema`） |
| `src/diagram/` | Graphviz DOT、Mermaid、D2、PlantUML 和 Excalidraw，使用分层布局 |
| `src/cad/` | DXF、DWG、STEP、SXF (P21 与 SFC) 图纸（`sxf/`）、IGES、IFC、网格、PCB、G-code 和仿真格式，以及供 `reverse` 使用的 CAD 输出 |
| `src/geospatial/` | GeoJSON、Shapefile、GeoPackage、KML、GPX 和其他 GIS 格式；有上限的 XML 树 `xml_tree.rs` |
| `src/metafile/` | Windows EMF 和 WMF |
| `src/chart/`、`src/table/`、`src/math/`、`src/qr/` | 共用的渲染器：图表、分页表格、LaTeX 公式，以及二维码和条形码 |
| `src/vectorize/` | 把 PNG、JPEG 和其他栅格图像描摹为矢量路径 |
| `src/jpeg2000.rs` | 在上限内读取 JPEG 2000 图像的头部 |
| `src/library.rs` | `docsvg library` 背后的转换结果资料库：条目文件夹、由原文件 SHA-256 和绘制选项生成的 ID，以及按标题、标签或内容查找 |
| `src/digest.rs` | SHA-256 和小写十六进制，供文件库、清单、模板、动效、审阅和 MCP 共用 |
| `src/prompt.rs` | `docsvg prompt` 背后的提示词页面：按阅读顺序的带位置文本、压缩的 SVG、粗略的令牌数和页面预算 |
| `src/check.rs`、`src/check/` | `docsvg check` 背后的检查：针对人或模型写出的 SVG，检查标记、不安全内容、页面外的图形（`<use>` 按其绘制位置）、溢出框或重叠的文字（字幕按显示时间） |
| `src/layered/` | `docsvg layered` 背后由一张图片生成的可编辑分层素材：带版本的图层素材格式、经由共用 SVG 检查的读取与验证、带图层 ID 的合成、连同定义取出单个部件、与源图片并排的预览、移动/隐藏/换色/改字/描摹编辑、报告哪些仍是图片的 SVG/PNG/Office 导出、低置信度文字/未解析字体/推断拆分的审阅、导入源文档自身的分组、评估，以及推断结构的适配器接口 |
| `src/layered_cli.rs` | 命令行的 `docsvg layered` 子命令 |
| `src/layers.rs` | 按 Qwen-SVG 等"代码即媒体" SVG 的四种角色，统计 SVG 画了什么、怎么动、写了什么、播放什么：图形、动作时长、文字、`<cosine>`/`<band>` 音频窗口；去掉音频，或去掉音频、脚本和动画得到静止画面 |
| `src/codeaudio.rs` | 按 Qwen-SVG 报告把 Qwen-SVG 风格 SVG 中的 `<cosine>` 和 `<band>` 音频代码解码成声音：错开一个跳步叠加的 MDCT 帧、分段和帧增益、频带噪声；找出能听到声音的时间并写出 WAV，是 `docsvg media` 和 `caption-audio` 的基础 |
| `src/timeline.rs` | 绘制会动的 SVG 在指定秒数时的样子：按层叠、时间函数和填充模式套用 SMIL `set`/`animate`/`animateTransform` 和 CSS `@keyframes`，把渲染器忽略的 CSS transform 写进属性，并按显示时间划分字幕 |
| `src/motion/` | `docsvg motion` 背后的静态 SVG 素材可编辑动效：带版本的动效格式、对照素材 ID 的验证、取值与应用状态、经由 `timeline.rs` 绘制帧、报告丢弃效果的动画 SVG（SMIL）与 Lottie 导出、换色与替换文字、限制，以及模型生成动效的适配器接口；`video.rs` 把状态或 SVG 自身的时间轴作为视频读取（元数据、按所选秒数、尺寸和裁剪绘制的帧、区间声音、读取记录），并把带时间的发现变成标注 |
| `src/motion_cli/` | 以只读方式对照动作采样索引检查带时间的意见；`docsvg motion read` 和 `findings` |
| `src/motion_cli.rs` | 命令行的 `docsvg motion` 子命令 |
| `src/text_encoding.rs` | 在能可靠判断编码时，读取以 UTF-16、Shift_JIS 或 EUC-JP 保存的 CSV、TSV、Markdown 和文本 |
| `src/similarity.rs` | `docsvg check --reference` 背后的比较：绘制出的 SVG 与目标图片有多接近，包括像素、结构（SSIM）和轮廓相似度、像素分数会误导时的提示，以及差异图 |
| `src/simtest/` | `docsvg simtest` 背后的仿真测试契约：带图纸版本绑定到 SVG 元素的条件，在运行前拒绝单位、坐标系、标定不一致、过期图纸和不支持输入的检查，适配器接口与伪运动学适配器，推进虚拟时间的协调器，轨迹读取与判定，以及结果叠加图 |
| `src/simtest_cli.rs` | 命令行的 `docsvg simtest` 子命令 |
| `src/counterexample/` | `docsvg counterexample` 背后的反例生成：基准场景与声明式变体空间的规格，拒绝单位、坐标系、标定不一致，过期图纸、契约和资源，不支持的参数和物理属性的检查，one-at-a-time、grid 和带 seed 的 random 生成器，摆放检查，在 simtest 适配器上运行，缩小搜索，带 manifest 和叠加图的数据集，以及 replay |
| `src/counterexample_cli.rs` | 命令行的 `docsvg counterexample` 子命令 |
| `src/failure/` | `docsvg failure` 背后的失败运行假设：`recording.rs` 读取返回的帧并核对哈希，`context.rs` 负责告诉模型的内容及其回答模式，`examine.rs` 为每个假设生成反例规格并对结果分类，`compare.rs` 把复现的用例绘成动效并与录制帧对照，`report.rs` 负责叠加图、标注和 Markdown，`gap.rs` 负责模型指出的差异 |
| `src/failure_cli.rs` | 命令行的 `docsvg failure` 子命令（`context`、`test`、`differences`、`schema`） |
| `src/demonstration/` | `docsvg demonstration` 的示范草稿：`context.rs` 是告诉模型的内容和回答模式，`examine.rs` 查找引用、检查上限并通过 `workcard` 填写卡片，`place.rs` 把草图与地图的禁入区域对照，`report.rs` 是 Markdown 和标注所带的秒数 |
| `src/demonstration_cli.rs` | 命令行的 `docsvg demonstration` 子命令（`context`、`draft`、`schema`） |
| `src/scout/` | `docsvg scout` 的缺陷寻找：`explore.rs` 在上限内尝试文件，`probe.rs` 在单独进程中转换一个文件并遮盖消息，`draft.rs` 尝试模型编造的文件并写出 Issue 草稿 |
| `src/scout_cli.rs` | 命令行的 `docsvg scout` 子命令（`list`、`run`、`context`、`draft`、`schema`） |
| `src/motion/fit.rs` | `docsvg motion fit` 让动效贴近参考视频的处理：告诉模型的内容、把关键帧写入动效，以及在每个参考帧上测量差异 |
| `src/labelled/`、`src/labelled_cli.rs` | `docsvg labelled` 从图纸制作带标签图像的处理：每次只改一处的场景、待检查的图像与掩码、合格图像的数据集，以及模型与人的一致率 |
| `src/redraw/`、`src/redraw_cli.rs` | `docsvg redraw` 只重画漏掉的线的处理：取出有线条的图层、把照片叠放到作业计划上、沿每条线测量墨迹，以及剩余作业的记录 |
| `src/fwtrace/` | `docsvg trace` 背后的固件跟踪索引：会话、符号表、动作日志和指令跟踪的格式，带上限的逐行读取和适配器接口（docsvg 的 JSON Lines、未验证的 Renode 文本），拒绝其他运行、版本或构建并先按 ID 精确匹配、再按有界时间窗口把片段对应到作业的关联器，双向查询，以及活动叠加图 |
| `src/fwtrace_cli.rs` | 命令行的 `docsvg trace` 子命令 |
| `src/kernel_eval/` | `docsvg kernel-eval` 背后的 kernel 评估：计划、报告和比较的模型，按版本和物理比例固定的 SVG 用例，带插桩 twin 的内置 kernel，独立的参考几何与质量指标（Hausdorff、面积和长度误差、拓扑、栅格 IoU），Pareto front，外部测量 trace 的导入，以及两个 kernel 的比较 |
| `src/kernel_eval_cli.rs` | 命令行的 `docsvg kernel-eval` 子命令 |
| `src/goal/` | `docsvg goal` 背后的改进目标：目标文件，用默认转换、kernel-eval 比较和安全上限测量并对照基准成绩单判定的成绩单，以及带停止条件的历史；不运行命令，也不调用模型 |
| `src/goal_cli.rs` | 命令行的 `docsvg goal` 子命令 |
| `src/action_sketch/` | `docsvg sketch` 背后的动作草图：RobotSketchDocument 模型及其上限、带代码的校验、显示步骤与坐标投影、编辑用叠加图与策略用图片、把手工编辑变成补丁的 SVG 读取、带版本的补丁、回执与幂等指令账本、策略配置与带录制和假后端的 Action-Sketcher 适配器、通过平面、针孔加深度和 spatial 标定的坐标系解析、录制及其重放，以及离线指标 |
| `src/sketch_cli.rs` | 命令行的 `docsvg sketch` 子命令 |
| `src/condition/` | `docsvg condition` 背后的图像生成空间条件：选中元素的轮廓、蒙版和 ID 蒙版图像及坐标 manifest、受保护的前景及其合成，以及模型适配器的约定 |
| `src/mcp.rs` | `docsvg mcp` 背后的 Model Context Protocol 服务器：读取请求，检查路径是否在给定的文件夹内，并按名称把工具调用交给 `src/mcp/` 中对应的分组 |
| `src/mcp/` | 访问这些工具的其他方式：`policy.rs`（提供哪些工具、`--read-only` 和 `--allow-tool`，以及结果的大小）、`http.rs`（回环地址上的 Streamable HTTP，带 Bearer 令牌、Origin 和 Host 检查及各项上限）、`responses.rs`（带调用日志的 Responses API 函数工具桥接）；以及从 `mcp.rs` 拆出的工具组，每组的模式定义、处理代码和测试放在同一文件：`workspace.rs`（`workspace_render`、`workspace_query`、`workspace_apply`）、`annotations.rs`（`index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations`、`reanchor_annotations`）、`recipes.rs`（`validate_recipe`、`plan_recipe`、`validate_work_card`、`validate_action_sketch`、`verify_answer`、`compare_annotations`）、`sessions.rs`（`evaluate_bindings`、`read_session`、`validate_session`）、`machines.rs`（`fabricate_profile`、`simtest`、`counterexample`、`firmware_trace`、`kernel_eval`、`spatial_map`、`plan_work`）、`media.rs`（`play_media`、`animate_svg`、`read_motion_video`）、`generation.rs`（`condition_export`、`condition_composite`、`layered_asset`）、`visual.rs`（`compose_visual`、`render_template`）、`documents.rs`（`convert_document`、`read_pages`、`web_page`、`library_search`）、`svg.rs`（`check_svg`、`render_svg`）、`capabilities.rs`（`capabilities`） |
| `src/mcp_cli.rs` | `docsvg mcp` 的传输方式选项 |
| `src/sdk/` | `docsvg manifest` 和 `docsvg annotate` 背后的锚点与标注：转换后文档的清单和元素索引、选择器、标注约定、定位、命中测试、迁移到新版本、叠加层、导出、实验性的时间和图层锚点、基于测试文档的测量、标注会话（`session.rs`），以及 `docsvg recipe` 背后的检查配方（`sdk/recipe/`） |
| `src/sdk_cli.rs` | `docsvg manifest`、`docsvg annotate` 和 `docsvg session` 子命令 |
| `src/sdk/grounding/` | `docsvg annotate verify-answer` 背后的有据回答核验：回答和报告的类型、引文规范化的层级（exact、whitespace、NFKC、hyphenation）及其到页面文本的映射、数值和单位、computed 主张的公式，以及用标注解析器查找每条引用、判定每条主张并保留或剔除其依据的核验器 |
| `src/grounding_cli.rs` | `docsvg annotate verify-answer` 和 `answer-schema` 子命令 |
| `src/sdk/compare.rs` | `docsvg annotate compare` 背后的多模型 sidecar 和有据回答比对：在一个版本上解析，按文本范围、元素和矩形重叠建立对应，精确与规范化后的内容比较，agree、disagree、only_in、unresolved 和 set apart 分组，审阅队列及其会话命令，以及按颜色区分的叠加层 |
| `src/compare_cli.rs` | `docsvg annotate compare` 子命令 |
| `src/sdk/remarks.rs` | `docsvg annotate import-remarks` 背后的会议录像意见导入：意见候选、裁到屏幕共享区域的帧与各页绘制结果的比较、帧与页面的判定、用有据回答核验器查找引文、带 `media_time_range` 证据的标注、位置未定的意见、报告及其会话命令 |
| `src/remarks_cli.rs` | `docsvg annotate import-remarks` 子命令：帧列表与 `docsvg motion read` 记录、页面图片、录像哈希核对 |
| `src/recipe_cli.rs` | `docsvg recipe` 子命令：检查、计划、试运行、应用和重放检查配方 |
| `src/workcard/` | `docsvg workcard` 背后的机器人作业卡：卡片与规格模型、根据配方和标注生成、在当前修订版上验证每条依据、绑定内容摘要的审阅与签核、依据观测的判定、通过 `RobotAdapter` 边界和假适配器的可恢复运行，以及可打印的卡片（`card.template.json`） |
| `src/workcard_cli.rs` | `docsvg workcard` 子命令 |
| `src/workspace_cli.rs` | `docsvg workspace` 子命令 |
| `src/binding/` | `docsvg binding` 背后的观测绑定：图纸元素与设备测点之间的约定、套用观测并确定状态和重新观测请求的评估、单位换算、状态叠加层、迁移到图纸新版本、请求台账、记录的和假的观测适配器，以及从巡检视频读取（`video.rs`：不含正常范围的、给读视频模型的提问，把其回答变成以录像哈希和秒数为依据的推定观测，以及把请求列为下次要拍摄的内容） |
| `src/binding_cli.rs` | 命令行的 `docsvg binding` 子命令（包括 `video-question`、`import-video`、`video-requests` 和录像的哈希计算） |
| `src/work_cli.rs` | `docsvg work` 子命令：检查、计划、核对、模拟、对账和写出 G-code |
| `src/capabilities.rs`、`src/capabilities/` | 每个运行环境（Rust、Node.js、Python、浏览器、CLI、MCP）能做什么，是 `docsvg capabilities` 和所有 `capabilities()` 的基础：操作、按路径和从内存读取的格式、文本位置、上限和稳定的错误代码，每项都带支持级别和原因 |
| `src/review.rs` | 为 Node.js 和 Python 包以值的形式提供 `check`、`render_png`、`similarity` 和 `prompt`，以及从完成的 SVG 估算的文本范围 |
| `src/text_encoding.rs` | 以 UTF-16、Shift_JIS 或 EUC-JP 保存的纯文本输入（CSV、TSV、Markdown、文本），仅在能明确判断编码时解码，并以警告说明所用编码 |
| `src/local_resource.rs` | 解析输入以相对于自身的路径引用的文件，且不离开其所在的文件夹 |
| `src/xml_escape.rs` | 写入 XML 和 SVG 的文本转义，所有写出共用：SVG 用的 `text` 和 `attr`，覆盖层、draw.io、模板和 `reverse` 用的 `markup`、`quoted`、`single_line`；XML 不允许的字符会被丢弃 |

> [!TIP]
> 要找某个扩展名对应的读取器，请在 `src/convert.rs` 中搜索带引号的扩展名，例如 `"dxf" =>`。然后 `convert_path_with` 中 `match format` 的对应分支会给出该读取器的模块。

## 转换之后 {#after}

| 路径 | 用途 |
|---|---|
| `src/transform/` | `transform_svg`：压缩、舍入数字、重新着色、使其自适应；`docsvg transform` 还通过 `src/svgz.rs` 读写 SVGZ |
| `src/reverse/` | `svg_to_document`：把 SVG 页面转为 Office、PDF、draw.io、图像，以及经由 `src/cad/` 转为 CAD 和 3D 文件；`scene.rs` 为 `--editable` 把 SVG 读成形状、文字和图片，`pptx.rs`、`docx.rs`、`xlsx.rs` 和 `drawio_shapes.rs` 负责写出 |
| `src/code/` | 把 SVG 转为 React（JSX 或 TSX）、Vue、Svelte 和 HTML 代码，或一个 data URI |
| `src/visual_spec/` | `docsvg compose` 背后的可视化规格作图：带版本的模型、附原因的检查、布局、编译为页面模型、旁注文件、变更、模型提供方接口，以及 PNG、PDF、PPTX 导出报告 |
| `src/templates/` | `docsvg template` 背后的制作模板：模板模型、CSV 和 JSON 记录、按区域设置书写的类型化值（数字、金额、日期）、绑定、显示和重复规则、每个渠道的规格，以及绘制所有记录并写出清单的运行流程 |
| `src/deck/` | `docsvg compose deck` 背后的审批幻灯片：deck 模型和记录的回答、页面种类及其起始页、直接写出数字的检查、页面检查（与模板相同的绑定填入、画出的文字、工作区的重叠、留白和对齐查询）、经由 visual spec 重试循环的运行、整套 PPTX 和 PDF 以及可编辑或成为图片的报告，从转换后的幻灯片读出颜色和字体，以及把已接受的意见应用到完成的文稿并确认其余未变的 `revise.rs` |
| `src/deck_cli.rs` | `docsvg compose deck` 子命令 |
| `src/web/` | `docsvg web`：把文档的一页变成响应式网页项目。`scene.rs` 列出页面内容，`structure.rs` 找出标题、段落、图、面板、链接和操作，`assets.rs` 把图裁成 SVG，`html.rs` 是内置适配器，`layout.rs` 检查各宽度下的布局，`validate.rs` 把任意 HTML 与页面对照 |
| `src/workspace/` | `docsvg workspace` 背后的可视化工作区：带 revision 的可视化规格场景、带类型的操作及其差异、冲突、快照、分支与重放、附 exactness 的精确几何查询、纸张排布任务、可裁剪且有上限的视图，以及带假代理和运行指标的代理接口 |
| `src/work_ir/` | `docsvg work`：把 SVG 的线条、图形和曲线变成已校准双轴机器的作业计划（MotionRecipe），包括从 SVG 到工作面再到机器的显式坐标变换、按物理容差展平、输出前的拒绝、以运行 ID、操作 ID 和输入摘要为键且不重复执行的恢复、带轨迹和叠加图的模拟机器，以及按机器配置生成的 G-code |

## src/ 之外 {#outside}

| 路径 | 用途 |
|---|---|
| `bindings/python`、`bindings/node`、`bindings/wasm` | 很薄的绑定层，转换选项、报告和错误，并调用同样的 Rust 函数 |
| `tests/*.rs` | Rust 集成测试，例如 `conversion.rs`、`reverse.rs` 和 `visual_verification.rs` |
| `tests/test_*.py` | 针对脚本、网站、示例和发布的检查 |
| `scripts/` | 生成示例、网站和图，安装程序以及发布检查 |
| `site/assets/data/formats.json` | `docsvg formats`、网站和测试都读取的格式列表 |

## 想改什么，去哪里找 {#where}

| 你想修改 | 去这里找 |
|---|---|
| 文件交给哪个读取器 | `src/convert.rs` 中的 `SourceFormat::detect` |
| 某种格式绘制什么、给出什么警告 | 它在 `src/<family>/` 中的读取器，以及它在 `formats.json` 中的条目 |
| 每个页面的 SVG 如何写出 | `src/svg.rs` |
| 某个上限的默认值 | `src/convert.rs` 中的 `ConvertOptions`；读取器自己的上限见其 `MAX_*` 常量 |
| 命令行选项 | `src/main.rs`，然后是 `content.json` 中的开发者参考 |
| Python 或 Node.js 中的选项 | `bindings/python/src/lib.rs` 或 `bindings/node/src/lib.rs`，以及它们的类型定义 |
| `reverse` 写出什么 | `src/reverse/mod.rs`，CAD 和 3D 目标还要看 `src/cad/` |

## 按格式查找修改位置 {#by-format}

每张表列出一种格式的文件和覆盖它们的测试。用文件名和括号中的词运行一张表的测试，例如：

```bash
cargo test --locked --test conversion drawio
```

### draw.io {#by-format-drawio}

| 要修改 | 去这里找 |
|---|---|
| 读取页面、单元格和图层 | `src/drawio/mod.rs` 中的 `convert` |
| 形状画成什么 | `src/drawio/shapes.rs`；BPMN 形状在 `src/drawio/bpmn.rs` |
| 连接线和箭头 | `src/drawio/edge.rs` |
| 标签文字和换行 | `src/drawio/label.rs` |
| 形状库（`--stencils`） | `src/drawio/stencil.rs` |
| 测试 | `tests/conversion.rs`（`drawio`）、`tests/reverse.rs`（`drawio`） |
| 示例 | `samples/source/sample.drawio`，由 `scripts/make_samples.py` 中的 `build_drawio` 生成 |

### Visio {#by-format-visio}

| 要修改 | 去这里找 |
|---|---|
| `.vsdx`、`.vsdm`、`.vstx`、`.vstm` | `src/document/vsdx.rs` 中的 `parse_page` 和 `render_page` |
| `.vdx`（Visio XML） | `src/document/vdx.rs`，每页用同一个 `render_page` 绘制 |
| `.vsd` 等二进制文件 | `src/document/legacy_visio.rs`：只生成摘要页，不解码图形本身 |
| 哪个文件交给哪个读取器 | `src/convert.rs` 中 `SourceFormat::Visio` 的分支 |
| 测试 | `tests/conversion.rs`（`visio`）、`tests/visual_verification.rs`（`vsdx`、`vdx`、`visio`） |

### PDF {#by-format-pdf}

| 要修改 | 去这里找 |
|---|---|
| 页面、内容流、文字、图片、注释 | `src/pdf.rs`：文件用 `convert`，内存数据用 `convert_bytes` |
| 内容流解释器：在页面预算内执行操作并分派各运算符；其他方法每类运算符一个文件 | `src/pdf/interpreter.rs`、`src/pdf/interpreter/` |
| 解释器的文字运算符：移动文字位置、显示字符串及其步进、Type3 字形、文字裁剪 | `src/pdf/interpreter/text.rs` |
| 解释器的路径绘制运算符：当前路径的填充和描边、`W` 与 `W*` 设置的裁剪 | `src/pdf/interpreter/path.rs` |
| 解释器的颜色运算符：色彩空间、当前颜色、由图案生成的填充（渐变、函数渐变和网格渐变、平铺图案） | `src/pdf/interpreter/color.rs` |
| 解释器的渐变运算符 `sh`：覆盖当前裁剪的渐变、函数渐变、两圆互不包含的径向渐变、网格渐变 | `src/pdf/interpreter/shading.rs` |
| 解释器中由 `Do` 绘制的表单 XObject：查找、可选内容、在其矩阵、裁剪、组和软蒙版中绘制表单 | `src/pdf/interpreter/xobject.rs` |
| 解释器中由 `Do` 和内嵌图像绘制的图像：按过滤器和色彩空间解码样本、JPX 图像及其软蒙版、图像蒙版、图像节点 | `src/pdf/interpreter/image.rs` |
| 解释器的注释：把链接记录为超链接并绘制边框、放在注释矩形中的外观流、没有外观的注释和表单字段的替代绘制 | `src/pdf/interpreter/annotation.rs` |
| 解释器中由 `d` 和 `gs` 设置的图形状态参数：虚线样式、ExtGState 的条目、ExtGState 设置的软蒙版 | `src/pdf/interpreter/ext_gstate.rs` |
| 解释器的命名资源：从内向外在当前内容流的资源字典中按名称查找 | `src/pdf/interpreter/resource.rs` |
| 解释器的可选内容：判断组或成员资格字典（含可见性表达式）是否可见，用于标记内容、XObject 和注释 | `src/pdf/interpreter/optional_content.rs` |
| 解释器中带 `/ActualText` 的标记内容：记录该序列绘制的节点，以及代替它们提取的文本 | `src/pdf/interpreter/actual_text.rs` |
| 14 种标准字体的字宽 | `src/pdf_base14.rs` |
| 字体：根据编码、字宽和 CMap 构建解码器，并把嵌入字体的字形转成轮廓 | `src/pdf/font.rs` |
| 字体名：去掉子集标记的名称、CSS 字体栈、符号字体的替代、是否把文字绘制为轮廓 | `src/pdf/font_name.rs` |
| 表单字段：选项、用于显示的文本字符串、默认外观字符串及其填充颜色 | `src/pdf/form.rs` |
| 读取与修复损坏的文件：重建交叉引用表、流长度、加密过滤器 | `src/pdf/load.rs` |
| 为没有外观的注释绘制的外观：自由文本、线、多边形、墨迹、线端 | `src/pdf/annotation.rs` |
| 已绘制节点的混合模式、挖空组和亮度蒙版 | `src/pdf/blend.rs` |
| CMap：ToUnicode 映射表和嵌入的 CID CMap | `src/pdf/cmap.rs` |
| 色彩空间：分量个数和到 sRGB 的转换 | `src/pdf/color.rs` |
| 内容流：ASCIIHex 及页面预算内的宽松解码、在运算符边界切分长流、注释、记号查找 | `src/pdf/content.rs` |
| 文档和页面的信息：继承的页面框、用户单位、资源和页面矩阵、隐藏的可选内容、地理空间视口、嵌入文件、签名、XFA | `src/pdf/document.rs` |
| 渐变、传递函数和色调使用的函数（采样、指数、拼接、计算器） | `src/pdf/function.rs` |
| 图像样本：PNG 预测器、补足到声明大小、模板蒙版、JPX 遮罩色、带软蒙版的重采样 | `src/pdf/image.rs` |
| 图像数据：内嵌图像、CCITT 传真及损坏行的修复、JBIG2、JPEG、色键蒙版、软蒙版及其传递函数 | `src/pdf/codec.rs` |
| 网格渐变：读取三角形和面片网格并切成三角形 | `src/pdf/mesh.rs` |
| 渐变：轴向和径向渐变的延伸、按单元格绘制的函数渐变、两圆互不包含的径向渐变、网格三角形的节点 | `src/pdf/shading.rs` |
| 单元测试用的字体 | `src/pdf/font_test_data.rs` |
| 测试 | `tests/conversion.rs`（`pdf`）、`tests/visual_verification.rs`（`pdf`）、`tests/reverse.rs`（`pdf`） |
| 示例 | `samples/source/sample.pdf`，由 `scripts/make_samples.py` 中的 `build_pdf` 生成 |

### Excel（XLSX） {#by-format-xlsx}

| 要修改 | 去这里找 |
|---|---|
| 工作表、单元格、打印区域、分页 | `src/ooxml/xlsx.rs` 中的 `convert` 和 `convert_bytes` |
| 工作表中的图表 | `src/ooxml/chart.rs` |
| 打开 ZIP 包 | `src/ooxml/package.rs` |
| `.xls` 和 `.xlsb` | `src/ooxml/xls.rs`、`src/ooxml/xlsb.rs` |
| 测试 | `tests/conversion.rs`（`xlsx`）、`tests/reverse.rs`（`xlsx`） |
| 示例 | `samples/source/sample.xlsx`，由 `scripts/make_samples.py` 中的 `build_xlsx` 生成 |

### reverse {#by-format-reverse}

| 要修改 | 去这里找 |
|---|---|
| 哪个扩展名写出哪种格式 | `src/reverse/mod.rs` 中的 `ReverseFormat` |
| 读取 SVG 页面 | `src/svg/reader.rs` |
| PowerPoint、Word、Excel、PDF | `src/reverse/mod.rs` 中的 `write_pptx`、`write_docx`、`write_xlsx`、`write_pdf` |
| draw.io，以及由嵌入的源数据还原可编辑形状 | `src/reverse/mod.rs` 中的 `write_drawio`；`src/svg/reader.rs` 中的 `extract_embedded_source` |
| 把源数据放进页面（`--embed-drawio-source`） | `src/svg.rs` 中的 `write_page` |
| CAD 和 3D 文件 | `src/cad/` 中各格式的 `writer` 模块，例如 `src/cad/dxf/` |
| 测试 | `tests/reverse.rs`；用 `drawio`、`dxf` 或 `pptx` 等词只运行一个目标。`--editable` 由 `tests/reverse_editable.rs` 和 `tests/reverse_roundtrip.rs` 覆盖 |

## 注意事项 {#pitfalls}

> [!WARNING]
> **`src/document/` 不是一个模块。** 每个文件都是一个独立的读取器；请阅读你的格式对应的那个文件，而不是整个文件夹。

> [!WARNING]
> **私有模块不是公共 API。** `convert`、`drawio`、`ooxml`、`pdf` 和 `reverse` 在 `src/lib.rs` 中是私有的；只有 `lib.rs` 重新导出的内容对调用方和绑定是稳定的。

> [!WARNING]
> **保持本页完整。** 只要任一语言的本页缺少 `src/` 的某个条目，`tests/test_site.py` 就会失败。

## 相关页面 {#related}

- [document-svg 内部结构](internals.md): 环境准备、CI 运行的检查、绑定和发布。
- [架构](architecture.md): 一次转换如何流经这些模块。
- [添加一种格式](contributing-format.md): 逐步讲解如何添加一个读取器。
- [参考](https://ryusui-hiro.github.io/document-svg/reference.html): 供调用方使用的公共 API。
