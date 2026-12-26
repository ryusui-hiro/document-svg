# Docker 镜像

两个小型服务镜像：一个用于 [FastAPI 示例](recipe-fastapi.md)，基于已发布的 wheel 构建；一个用于 [Express 示例](recipe-node-server.md#express)，基于 npm 包构建。两者都不需要 Rust、编译器或 Office：转换器已预先构建在包中。

> 下面的 Dockerfile 并未为本指南实际构建过，因为当时没有可用的 Docker 引擎。它们安装的每个包都针对 x86-64 Linux 检查过：wheel 用 `pip download --platform …` 解析，npm 包用 `npm ci --os=linux --libc=musl` 解析。

## Python 镜像 {#python}

放在 FastAPI 示例的 `app.py` 旁边：

```text
# requirements.txt
document-svg==2.1.0
fastapi==0.165.2
uvicorn==0.56.0
python-multipart==0.0.34
```

```dockerfile
# Dockerfile
FROM python:3.12-slim

ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 PIP_NO_CACHE_DIR=1
WORKDIR /app

COPY requirements.txt .
# Wheels only: fail here rather than try to compile anything from source.
RUN pip install --only-binary=:all: -r requirements.txt

COPY app.py .
RUN useradd --system --uid 10001 app
USER app

EXPOSE 8000
CMD ["uvicorn", "app:app", "--host", "0.0.0.0", "--port", "8000"]
```

```text
# .dockerignore
.venv
__pycache__
*.pyc
```

```bash
docker build -t docsvg-preview .
docker run --rm -p 8000:8000 --memory 1g --read-only --tmpfs /tmp docsvg-preview
curl -F file=@report.pdf http://localhost:8000/preview
```

响应与 [FastAPI 示例](recipe-fastapi.md#output)中展示的相同。document-svg wheel 安装后会使镜像增大约 30 MB。

## Node.js 镜像 {#node}

放在 Express 示例的 `server.mjs` 旁边，另有由 `npm install express document-svg` 生成的 `package.json` 和 `package-lock.json`：

```dockerfile
# Dockerfile
FROM node:22-alpine

ENV NODE_ENV=production
WORKDIR /app

COPY package.json package-lock.json ./
RUN npm ci --omit=dev

COPY server.mjs .
USER node

EXPOSE 3000
CMD ["node", "server.mjs"]
```

```text
# .dockerignore
node_modules
npm-debug.log
```

```bash
docker build -t docsvg-preview-node .
docker run --rm -p 3000:3000 --memory 1g --read-only --tmpfs /tmp docsvg-preview-node
curl --data-binary @slides.pptx http://localhost:3000/api/preview/slides.pptx
```

在 Alpine 上，npm 会安装 `document-svg-linux-x64-musl`（或 `-arm64-musl`），大约 26 MB。在基于 Debian 的 `node:22-slim` 上，它会改为安装 glibc 构建；两者都可以使用。

## Arm 与 x86-64 {#multiarch}

wheel 和 npm 包都为这两种 Linux 架构发布，因此一个 Dockerfile 可以同时构建两者：

```bash
docker buildx build --platform linux/amd64,linux/arm64 -t registry.example.com/docsvg-preview:2.1.0 --push .
```

## 常见陷阱 {#pitfalls}

- **使用 2.4.0 或更早版本时，不要使用 `python:*-alpine`。** 这些发布版的 Linux wheel 只有 `manylinux_2_28`（glibc 2.28 或更高版本）；之后的发布版也有 musl wheel。没有 wheel 时，在 Alpine 上pip 会退而使用源码包，这需要 Rust 工具链和很长的构建时间。`--only-binary=:all:` 会让这种情况立即报错。Node.js 包确实有 musl 构建，因此 `node:*-alpine` 没有问题。
- **不要把 `node_modules` 放进构建上下文。** 从 Mac 复制来的 `node_modules` 文件夹包含 macOS 原生模块，它无法在 Linux 中加载。上面的 `.dockerignore` 可以防止这种情况，镜像内的 `npm ci` 会安装正确的构建。在 Mac 上写出的 lockfile 没有问题：它列出了所有平台的构建。
- **不要省略可选依赖。** 原生构建是 `document-svg` 的可选依赖，因此 `npm ci --omit=optional`（或 `--no-optional`）一个都不会安装，之后 `require('document-svg')` 会抛出错误。
- **`/tmp` 必须可写。** 这些示例把上传内容保存到临时文件夹。使用 `--read-only` 时，请像上面那样在 `/tmp` 为容器提供一个 `tmpfs`。
- **镜像中不需要字体。** SVG 只写明字体名称，由显示它的浏览器绘制文字，如[字体](office.md#fonts)所述。
- **按你设置的上限确定内存。** 容器需要为每个同时运行的转换留出空间：最多 `max_total_svg_bytes` 的返回 SVG，再加上正在绘制的页面所需的大约 `largest_page_ir_bytes`。转换几个你手头最大的真实文件，从它们的报告中读出这两个数字，再乘以工作进程数。
- **固定版本。** `document-svg==2.1.0`（或 `"document-svg": "2.1.0"`）可以避免重新构建时页面在不知不觉中发生变化。请有意识地更改版本，并在更改时重新转换已缓存的页面，如[任务队列示例](recipe-queue.md#cache)所做的那样。
