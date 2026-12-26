# Docker image

Two small service images: one for the [FastAPI recipe](recipe-fastapi.md) built from the published wheel, one for the [Express recipe](recipe-node-server.md#express) built from the npm package. Neither needs Rust, a compiler or Office: the converter comes ready-built in the package.

> The Dockerfiles below were not built for this guide, because no Docker engine was available. Every package they install was checked for Linux on x86-64: the wheels were resolved with `pip download --platform …`, and the npm package with `npm ci --os=linux --libc=musl`.

## Python image {#python}

Next to `app.py` from the FastAPI recipe:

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

The response is the one shown in the [FastAPI recipe](recipe-fastapi.md#output). The document-svg wheel adds about 30 MB to the image once installed.

## Node.js image {#node}

Next to `server.mjs` from the Express recipe, with a `package.json` and `package-lock.json` made by `npm install express document-svg`:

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

On Alpine, npm installs `document-svg-linux-x64-musl` (or `-arm64-musl`), about 26 MB. On a Debian-based `node:22-slim` it installs the glibc build instead; both work.

## Arm and x86-64 {#multiarch}

The wheel and the npm package are published for both Linux architectures, so one Dockerfile builds both:

```bash
docker buildx build --platform linux/amd64,linux/arm64 -t registry.example.com/docsvg-preview:2.1.0 --push .
```

## Pitfalls {#pitfalls}

- **Do not use `python:*-alpine` with 2.4.0 or older.** The Linux wheels of those releases are `manylinux_2_28` (glibc 2.28 or newer) only; later releases have a musl wheel as well. Without one, pip on Alpine falls back to the source package, which needs a Rust toolchain and a long build. `--only-binary=:all:` turns that into an immediate error. The Node.js package does have musl builds, so `node:*-alpine` is fine.
- **Keep `node_modules` out of the build context.** A `node_modules` folder copied from a Mac holds the macOS native module, which cannot load in Linux. The `.dockerignore` above prevents that, and `npm ci` inside the image installs the right one. A lockfile written on a Mac is fine: it lists the builds for every platform.
- **Do not leave out optional dependencies.** The native builds are optional dependencies of `document-svg`, so `npm ci --omit=optional` (or `--no-optional`) installs none, and `require('document-svg')` then throws.
- **`/tmp` must be writable.** The recipes save the upload to a temporary folder. With `--read-only`, give the container a `tmpfs` at `/tmp`, as above.
- **No fonts are needed in the image.** The SVG names the fonts and the browser that shows it draws the text, as [Fonts](office.md#fonts) explains.
- **Size memory for the limits you set.** A container needs room for each conversion running at once: up to `max_total_svg_bytes` of returned SVG plus about `largest_page_ir_bytes` for the page being drawn. Convert a few of your largest real files, read those two numbers from their reports, and multiply by the number of workers.
- **Pin the version.** `document-svg==2.1.0` (or `"document-svg": "2.1.0"`) keeps a rebuild from changing the pages unnoticed. Change it deliberately, and convert cached pages again when you do, as the [job queue recipe](recipe-queue.md#cache) does.
