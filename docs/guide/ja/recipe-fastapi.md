# FastAPI のアップロード API

このレシピは、アップロードされた PDF、Word、Excel、PowerPoint、draw.io、BPMN のファイルを受け取り、すべてのページをサイズと警告付きの SVG として返す FastAPI のサービスです。アップロードはサイズの上限を設けながら少しずつ読み込み、変換は固定サイズのスレッドプールで実行してイベントループを空けておき、失敗の種類ごとに別の HTTP ステータスを返します。

## インストール {#install}

```bash
python -m pip install document-svg fastapi uvicorn python-multipart
```

FastAPI でフォームのアップロードを読むには `python-multipart` が必要です。Python 3.10 以降が必要です。

## サービス {#code}

```python
# app.py
import asyncio
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from fastapi import FastAPI, HTTPException, UploadFile
from document_svg import preview

MAX_UPLOAD = 20 * 1024 * 1024          # bytes accepted from the client
MAX_PAGES = 50
MAX_TOTAL_SVG = 64 * 1024 * 1024       # all returned SVG together
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx", ".drawio", ".bpmn"}

app = FastAPI()
# A fixed pool: at most four conversions at once, whatever the traffic.
# document-svg releases the GIL, so these threads really run in parallel.
pool = ThreadPoolExecutor(max_workers=4, thread_name_prefix="docsvg")


def convert_upload(path: Path) -> dict:
    return preview(
        path,
        max_input_bytes=MAX_UPLOAD,
        max_pages=MAX_PAGES,
        max_total_svg_bytes=MAX_TOTAL_SVG,
    )


def http_error(error: Exception) -> HTTPException:
    message = str(error)
    if isinstance(error, ValueError):
        if message.startswith("safety limit exceeded"):
            return HTTPException(413, message)      # too large, too many pages
        if message.startswith("unsupported input"):
            return HTTPException(415, message)
        return HTTPException(422, message)          # invalid input
    if isinstance(error, RuntimeError):
        return HTTPException(422, message)          # damaged PDF, ZIP or XML
    return HTTPException(500, "conversion failed")  # OSError: our problem, not theirs


@app.post("/preview")
async def preview_upload(file: UploadFile):
    suffix = Path(file.filename or "").suffix.lower()
    if suffix not in ALLOWED:
        raise HTTPException(415, f"expected one of {sorted(ALLOWED)}")

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        size = 0
        with path.open("wb") as out:
            while chunk := await file.read(1024 * 1024):
                size += len(chunk)
                if size > MAX_UPLOAD:               # stop reading, do not buffer the rest
                    raise HTTPException(413, f"upload is larger than {MAX_UPLOAD} bytes")
                out.write(chunk)

        loop = asyncio.get_running_loop()
        try:
            result = await loop.run_in_executor(pool, convert_upload, path)
        except (ValueError, RuntimeError, OSError) as error:
            raise http_error(error) from error

    return {
        "version": result["version"],
        "source_format": result["source_format"],
        "needs_review": result["needs_review"],
        "warnings": result["warnings"],
        "pages": [
            {
                "number": p["number"],
                "width_points": p["width_points"],
                "height_points": p["height_points"],
                "warnings": p["warnings"],
                "svg": p["svg"],
            }
            for p in result["pages"]
        ],
    }
```

各部分の役割は次のとおりです。

- アップロードは、新しく作った一時フォルダに `upload.pdf`（または `.docx` など）として保存します。クライアントが送ってきた名前をパスとして使うことはなく、変換に失敗してもフォルダは削除されます。
- `preview()` には、アップロードと同じバイト数の上限に加えて、ページ数の上限と返す SVG の上限を渡します。これで、ふつうのリクエストは小さく収まります。読み込み中のメモリの上限ではないので、プロセスやコンテナにもメモリの上限をかけてください。
- `run_in_executor(pool, …)` は変換を 4 つのスレッドのどれかに渡し、イベントループをほかのリクエストのために空けます。
- `http_error()` は、例外の型とメッセージの先頭を調べます。これらは変わりませんが、メッセージの残りの部分はバージョンによって変わることがあるので使いません。

## 実行する {#run}

```bash
uvicorn app:app --port 8000
curl -F file=@slides.pptx http://localhost:8000/preview
```

## 返ってくるもの {#output}

2 枚のスライドからなる PowerPoint ファイルの場合です（SVG のテキストはここでは短くしています）。

```json
{
  "version": "2.1.0",
  "source_format": "pptx",
  "needs_review": false,
  "warnings": [],
  "pages": [
    {"number": 1, "width_points": 720.0, "height_points": 405.0, "warnings": [],
     "svg": "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" …"},
    {"number": 2, "width_points": 720.0, "height_points": 405.0, "warnings": [], "svg": "…"}
  ]
}
```

使えないファイルの場合は次のとおりです。

| アップロード | ステータス | `detail` |
|---|---|---|
| `notes.txt` | 415 | `expected one of ['.bpmn', '.docx', '.drawio', '.pdf', '.pptx', '.xlsx']` |
| テキストファイルを `broken.pdf` に改名したもの | 422 | `PDF error: couldn't parse input: invalid file header` |
| ZIP を `empty.docx` に改名したもの | 422 | `invalid input: DOCX is missing word/document.xml` |
| 25 MB のファイル | 413 | `upload is larger than 20971520 bytes` |
| 60 ページの PDF | 413 | `safety limit exceeded: PDF contains 60 pages; maximum is 50` |

## ページを表示する {#show}

ブラウザでは、各 `svg` を Blob URL に変えて `<img>` に渡し、レイアウトがずれないようにページのサイズから `width` と `height` を指定します。コードは [Web ページにページを表示する](web.md#server)のガイドにあります。SVG のテキストを `innerHTML` に入れないでください。

## 落とし穴 {#pitfalls}

- **FastAPI は、関数が動く前にフォーム全体を読み込みます。** Starlette はアップロードをまずスプール付きの一時ファイルに保存します。そのため上のループで 20 MB を超えてディスクに書き込むことは止められますが、クライアントはすでにそれを送り終えています。アプリの手前でもボディのサイズを制限してください。たとえば nginx なら `client_max_body_size 20m;` です。
- **`async def` のエンドポイントで `preview()` を直接呼ばないでください。** 変換が終わるまで、ほかのすべてのリクエストが止まります。エンドポイントを普通の `def` で書いても動きますが、その場合 FastAPI は 40 スレッドの共有プールで実行するので、40 個の変換が同時に動くことになります。自前のプールなら数を決められます。
- **プールの大きさはマシンに合わせてください。** 1 つの変換はおよそ 1 コアを使い、`jobs` を指定すると PDF のページ用にスレッドが加わります。4 コアのマシンには、`jobs=1` で 4 ワーカーが合います。
- **変換は取り消せません。** クライアントが切断しても、スレッドは処理を最後まで続けます。1 つのリクエストにかかる時間を抑えるのは、入力とページ数の上限です。
- **大きな文書はレスポンスも大きくなります。** 細かい 50 ページは、JSON で数十 MB になることがあります。長い文書は、[ジョブキューのレシピ](recipe-queue.md)のように、バックグラウンドで変換してページを 1 つずつ返してください。
- **クライアントが送ってきた拡張子を残してください。** PDF と Office のファイルでは拡張子でファイルの読み方が決まるので、保存するコピーにも拡張子を残します。`report.docx` としてアップロードされた PDF のように拡張子が間違っているファイルは、PDF としては読まれず、422（`ZIP error: invalid Zip archive: Could not find EOCD`）で失敗します。これが返すべき正しい答えです。
