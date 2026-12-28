# Docker イメージ

小さなサービスイメージを 2 つ作ります。1 つは公開されている wheel から作る [FastAPI のレシピ](recipe-fastapi.md)用、もう 1 つは npm パッケージから作る [Express のレシピ](recipe-node-server.md#express)用です。どちらも Rust、コンパイラ、Office は要りません。変換器はビルド済みの状態でパッケージに含まれています。

> 以下の Dockerfile は、Docker エンジンを使えなかったため、このガイドのためにはビルドしていません。インストールするパッケージはすべて、x86-64 の Linux 向けに確かめました。wheel は `pip download --platform …` で、npm パッケージは `npm ci --os=linux --libc=musl` で解決しています。

## Python のイメージ {#python}

FastAPI のレシピの `app.py` と同じ場所に置きます。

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

レスポンスは [FastAPI のレシピ](recipe-fastapi.md#output)に示したものと同じです。document-svg の wheel は、インストール後にイメージをおよそ 30 MB 大きくします。

## Node.js のイメージ {#node}

Express のレシピの `server.mjs` と同じ場所に、`npm install express document-svg` で作った `package.json` と `package-lock.json` と一緒に置きます。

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

Alpine では、npm は `document-svg-linux-x64-musl`（または `-arm64-musl`）をインストールします。およそ 26 MB です。Debian ベースの `node:22-slim` では、代わりに glibc 版をインストールします。どちらでも動きます。

## Arm と x86-64 {#multiarch}

wheel と npm パッケージはどちらも Linux の両方のアーキテクチャ向けに公開されているので、1 つの Dockerfile で両方をビルドできます。

```bash
docker buildx build --platform linux/amd64,linux/arm64 -t registry.example.com/docsvg-preview:2.1.0 --push .
```

## 落とし穴 {#pitfalls}

- **2.4.0 以前では `python:*-alpine` を使わないでください。** それらのリリースの Linux 向け wheel は `manylinux_2_28`（glibc 2.28 以降）だけです。それより後のリリースには musl 向けの wheel もあります。wheel がない Alpine では pip がソースパッケージにフォールバックし、Rust のツールチェーンと長いビルドが必要になります。`--only-binary=:all:` を付けると、それがすぐにエラーになります。Node.js のパッケージには musl 版があるので、`node:*-alpine` は問題ありません。
- **`node_modules` をビルドコンテキストに入れないでください。** Mac からコピーした `node_modules` フォルダには macOS 用のネイティブモジュールが入っていて、Linux では読み込めません。上の `.dockerignore` でそれを防ぎ、イメージの中の `npm ci` が合うものをインストールします。Mac で書かれたロックファイルは問題ありません。すべてのプラットフォーム向けのビルドが記載されています。
- **オプションの依存関係を除かないでください。** ネイティブビルドは `document-svg` のオプションの依存関係なので、`npm ci --omit=optional`（または `--no-optional`）では何もインストールされず、`require('document-svg')` が例外を投げます。
- **`/tmp` は書き込めなければなりません。** レシピではアップロードを一時フォルダに保存します。`--read-only` を付ける場合は、上の例のように、コンテナの `/tmp` に `tmpfs` を割り当ててください。
- **イメージにフォントは要りません。** [フォント](office.md#fonts)で説明しているとおり、SVG はフォントの名前を記録するだけで、文字は SVG を表示するブラウザが描きます。
- **メモリは設定した上限に合わせて確保してください。** コンテナには、同時に動く変換それぞれの分の余裕が必要です。返す SVG の分として最大 `max_total_svg_bytes`、それに描画中のページの分としておよそ `largest_page_ir_bytes` です。実際に扱う最も大きなファイルをいくつか変換し、レポートからこの 2 つの数値を読み取って、ワーカーの数を掛けてください。
- **バージョンを固定してください。** `document-svg==2.1.0`（または `"document-svg": "2.1.0"`）にしておけば、再ビルドで気づかないうちにページが変わることはありません。バージョンは意図して変え、変えたときは [ジョブキューのレシピ](recipe-queue.md#cache)のように、キャッシュしたページを変換し直してください。
