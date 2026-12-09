# Flask のアップロード API

[FastAPI のレシピ](recipe-fastapi.md)を Flask で書いたもので、すでに WSGI サーバーで動いているアプリ向けです。Flask はリクエストごとに別のスレッドで処理し、document-svg は変換中に GIL を解放するので、エンドポイントから `preview()` を直接呼び出せます。

## インストール {#install}

```bash
python -m pip install document-svg flask
```

## エンドポイント {#code}

```python
# app.py
import tempfile
from pathlib import Path

from flask import Flask, jsonify, request
from document_svg import preview

app = Flask(__name__)
app.config["MAX_CONTENT_LENGTH"] = 20 * 1024 * 1024   # Flask answers 413 above this
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx"}


@app.post("/preview")
def preview_upload():
    upload = request.files.get("file")
    suffix = Path(upload.filename or "").suffix.lower() if upload else ""
    if suffix not in ALLOWED:
        return jsonify(error="Upload a PDF, Word, Excel or PowerPoint file."), 415

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        upload.save(path)
        try:
            result = preview(path, max_input_bytes=app.config["MAX_CONTENT_LENGTH"],
                             max_pages=50, max_total_svg_bytes=64 * 1024 * 1024)
        except ValueError as error:
            status = 413 if str(error).startswith("safety limit exceeded") else 422
            return jsonify(error=str(error)), status
        except RuntimeError as error:
            return jsonify(error=str(error)), 422

    return jsonify(
        needs_review=result["needs_review"],
        pages=[{"number": p["number"], "svg": p["svg"], "warnings": p["warnings"]} for p in result["pages"]],
    )
```

`MAX_CONTENT_LENGTH` を設定すると、ビューがそれより大きなリクエストを読んだ時点で、何かを保存する前に Flask が 413 を返します。同じ数値を `max_input_bytes` にも使います。

## 実行する {#run}

```bash
flask --app app run --port 8000
curl -F file=@report.pdf http://localhost:8000/preview
```

2 ページの PDF なら、レスポンスは `{"needs_review": false, "pages": [{"number": 1, "svg": "<?xml …", "warnings": []}, {"number": 2, …}]}` です。壊れた PDF では 422 と `{"error": "PDF error: couldn't parse input: invalid file header"}` が返り、25 MB のアップロードでは Flask 自身の 413 のページが返ります。

## 本番環境では {#production}

スレッド数を固定して実行してください。そのスレッド数が、同時に実行される変換の最大数になります。

```bash
python -m pip install gunicorn
gunicorn --workers 2 --threads 4 app:app
```

4 スレッドずつのプロセスが 2 つなので、最大 8 個のファイルを同時に変換します。[FastAPI のレシピ](recipe-fastapi.md#pitfalls)で説明しているとおり、この数はコア数とメモリに合わせてください。

## Django {#django}

同じビューは、Django でも `request.FILES["file"]` を使えば動きます。その `chunks()` を一時ファイルに書き込み、`preview()` を呼び出して `JsonResponse` を返します。Django は `FILE_UPLOAD_MAX_MEMORY_SIZE` を超えるアップロードを一時ファイルに保存しますが、ファイルサイズの上限は設けません。そのため `upload.size` を自分で確かめ、同じ数値を `max_input_bytes` に渡してください。

## 落とし穴 {#pitfalls}

- **開発用サーバーは本番向けではありません。** エンドポイントを試すだけなら `flask run` で十分です。本番ではプロキシの後ろで gunicorn、uWSGI、Waitress を使ってください。
- **`MAX_CONTENT_LENGTH` がなければ上限はありません。** その場合 Flask はどんな大きさのアップロードも受け付け、ビューが動く前に保存します。
- **gevent や eventlet のワーカーは役に立ちません。** 変換はネイティブコードであり、グリーンスレッドが処理を譲れる I/O ではありません。スレッドを使ってください。
