# 集成示例

这里的每个示例都是针对一种实际应用的完整集成，包含可以直接复制运行的代码、应得到的输出，以及需要避免的错误。[Python](python.md) 和 [Node.js](node.md) 指南讲解 API；这些页面则把它用到 Web 框架、容器、无服务器函数、任务队列、网站构建和文档列表中。

每个示例都针对已发布的包（`pip install document-svg`、`npm install document-svg`，版本 2.1.0）运行过。如果某个步骤无法在这里运行，示例中会说明。

:::cards
- [FastAPI 上传端点](recipe-fastapi.md): 上传一个文档，以 SVG 形式取回其页面，带有大小上限、固定大小的线程池，并把错误映射为 HTTP 状态码。
- [Flask 上传端点](recipe-flask.md): 用几行 Flask 实现同样的端点，适用于已有的 WSGI 应用。
- [Next.js 与 Express 路由](recipe-node-server.md): 基于 Node.js 绑定的异步 `preview()` 的 Next.js 路由处理程序和 Express 路由。
- [Docker 镜像](recipe-docker.md): 基于已发布的 wheel 或 npm 包构建的小型服务镜像，适用于 x86-64 和 Arm。
- [无服务器函数](recipe-serverless.md): 由上传到 S3 触发的 AWS Lambda 函数，说明冷启动和 `/tmp`，并附有 Cloud Run 的说明。
- [后台任务队列](recipe-queue.md): 由 RQ 或 BullMQ 工作进程转换大型 PDF，按报告中的 `version` 缓存，页面存放在 S3 中。
- [静态网站中的图表](recipe-static-site.md): 在 MkDocs、Docusaurus 或 Hugo 构建网站时，把 `.drawio` 和 `.bpmn` 文件绘制为 SVG。
- [文档列表的缩略图](recipe-thumbnails.md): 第一页缩略图，在加载之前就知道其尺寸。
:::

## 选择示例 {#choosing}

| 你的情况 | 从这里开始 |
|---|---|
| 一个用户上传文件后立即查看的 Web 应用 | [FastAPI](recipe-fastapi.md)、[Flask](recipe-flask.md) 或 [Next.js 与 Express](recipe-node-server.md) |
| 数百页的文件，或同时有很多文件 | [后台任务队列](recipe-queue.md) |
| 上传的文件存放在对象存储中 | [无服务器函数](recipe-serverless.md) |
| 以容器形式部署的服务 | [Docker 镜像](recipe-docker.md)，然后选一个 Web 示例 |
| 与 Markdown 放在一起的图表 | [静态网站中的图表](recipe-static-site.md) |
| 文档的列表或网格 | [文档列表的缩略图](recipe-thumbnails.md) |

## 每个示例都做的事 {#common}

- **为来自他人的文件设置上限。** 每个示例都把 `max_input_bytes`（`maxInputBytes`）、`max_pages` 和 `max_total_svg_bytes` 调得比默认值低；默认值是按可信文件设定的。
- **限制同时进行的转换数。** 在 Python 中，转换会释放 GIL，因此固定大小的线程池可以同时运行多个转换，而不会阻塞服务器。在 Node.js 中，转换在 libuv 线程池上运行，因此事件循环保持空闲。
- **按错误类型区分，而不是按措辞。** 上限、不受支持的格式和损坏的文件各自映射到不同的 HTTP 状态或任务结果。示例检查消息的开头（`safety limit exceeded`、`unsupported input`、`invalid input`）或 Python 异常类型，如[错误表](python.md#errors)所述。
- **以图像显示页面。** SVG 通过 Blob URL 或它自己的 URL 放进 `<img>`，从不放进 `innerHTML`。参见[在网页中显示页面](web.md#safety)。
- **把警告显示给用户。** `needs_review`（`needsReview`）和每页的 `warnings` 与页面一起传递，读者因此知道哪一页是近似结果。
