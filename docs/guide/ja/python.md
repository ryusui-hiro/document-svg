# Python

`document-svg` パッケージは、コマンドラインと同じ変換器を Python のプロセスの中で動かします。

サーバーは不要です。変換中は GIL を解放するので、ほかのスレッドは動き続けます。このガイドでは 4 つの関数を紹介し、続けて一括処理、ノートブック、Web サービス、エラー処理の完全な例を示します。

## 始める前に {#before}

- Windows、macOS、Linux（x64 または Arm64）上の Python 3.10 以降。
- コードを実行する環境にパッケージがインストールされていること。仮想環境と uv については[インストール](installation.md#python)で説明しています。

```bash
python -m pip install document-svg
```

## 簡単な例 {#quick}

```python
from document_svg import preview

result = preview("report.pdf")
print(result["page_count"], "pages")
svg_text = result["pages"][0]["svg"]   # the first page, as SVG text
```

## 4 つの関数 {#functions}

```python
from document_svg import convert, preview, reverse, transform
```

| 関数 | 何をするか | 戻り値 |
|---|---|---|
| `preview(path, **options)` | ファイルを変換し、すべてのページを SVG のテキストとして返します。ディスクには何も書き込みません。 | `PreviewReport`（dict） |
| `convert(path, folder, **options)` | ファイルを変換し、新しいフォルダか空のフォルダに `page-NNNN.svg` と `conversion.json` を書き出します。 | `ConversionReport`（dict） |
| `reverse(svg_or_folder, path, *, max_input_bytes=None, max_pages=None)` | SVG のページを PPTX、DOCX、XLSX、PDF、draw.io、DXF、PNG などのフォーマットにまとめます。`path` の拡張子でフォーマットが決まります。 | `ReverseReport`（dict） |
| `transform(svg, **options)` | SVG を縮小、丸め、色の変更、レスポンシブ化します。 | `str` を渡すと `str`、`bytes` を渡すと `bytes` |

パスには `str` と `pathlib.Path` のどちらも使えます。オプションはすべてキーワード専用引数です。レポートは `conversion.json` と同じフィールドを持つ普通の辞書で、`TypedDict` として型が付いているので、エディタや型チェッカーがキーを把握できます。インストールされているバージョンは `document_svg.__version__` で分かります。

## preview(): メモリ上のページ {#preview}

```python
from document_svg import preview

result = preview("quarterly-report.xlsx", max_pages=50)

print(result["source_format"], result["page_count"], "pages")
for page in result["pages"]:
    size = f'{page["width_points"]:.0f}×{page["height_points"]:.0f} pt'
    print(page["number"], size, page["warnings"])

svg_text = result["pages"][0]["svg"]   # complete SVG markup, a str
```

アプリには `preview()` が向いています。ページを返す API、ページを表示するデスクトップツール、ページを検査するテストなどです。返す SVG に使うメモリには、2 つの追加オプションで上限を設けられます。1 ページあたりの `max_svg_bytes`（デフォルト 64 MiB）と、全ページ合計の `max_total_svg_bytes`（デフォルト 256 MiB）です。

> [!TIP]
> `result["needs_review"]` は、文書またはいずれかのページに警告があると `True` になります。これを使って、結果を正確なものとして表示する代わりに、人が確認すべきものとして印を付けてください。

## convert(): ディスク上のページ {#convert}

```python
from pathlib import Path
from document_svg import convert

out = Path("preview/report")
report = convert("report.pdf", out, jobs=4)

for page in report["pages"]:
    print(out / page["svg"])          # preview/report/page-0001.svg …
```

- フォルダは新しいものか空のものでなければなりません。既存のファイルは上書きしません。空でないフォルダを指定すると、何かを書き込む前に `ValueError` が発生します。
- `jobs=4` を指定すると、PDF の 4 ページを同時に変換します。ほかのフォーマットは 1 ページずつ変換するので、`jobs` は効果がありません。
- `svgz=True` を指定すると、代わりに `page-NNNN.svgz` を書き出します。中身は同じ SVG を gzip で圧縮したものです。

## オプション {#options}

`preview()` と `convert()` は同じオプションを受け取ります。デフォルト値は、自分で作っていないファイルに対しても安全な値になっています。

| オプション | デフォルト | 何をするか |
|---|---|---|
| `jobs` | `1` | 同時に変換する PDF のページ数です。 |
| `max_pages` | `10000` | 書き出すページ、スライド、シートの最大数です。 |
| `max_input_bytes` | 512 MiB | 入力ファイルの最大サイズです。アップロードでは下げてください。 |
| `max_zip_entry_bytes` | 128 MiB | PDF や ZIP ベースのファイルの中で、展開後の 1 パートの最大サイズです。 |
| `max_xml_events` | `5000000` | 1 パートあたりの XML パーサーの最大ステップ数です。 |
| `precision` | `5` | 座標の小数点以下の桁数です。`2` にするとファイルが小さくなります。 |
| `include_metadata` | `True` | `False` にすると、各 SVG に来歴のメタデータを入れません。 |
| `outline_embedded_pdf_text` | `False` | PDF と Word ファイルの埋め込みフォントをアウトラインとして描画します。 |
| `embed_drawio_source` | `False` | 各 SVG に draw.io のソースを残し、あとで再編集できるようにします。 |
| `raster_tones` | `8` | 画像をトレースするときの階調数です。1〜16。 |
| `raster_fidelity` | `"standard"` | `"high"` にすると、ファイルは大きくなりますが画像をより忠実にトレースします。 |
| `stencil_paths` | `None` | draw.io の図形ライブラリです。パスのリストで指定します。 |
| `svgz` | `False` | `convert()` のみ。gzip で圧縮したページを書き出します。 |

## 例: フォルダを並列で変換する {#batch}

変換中は GIL を解放するので、スレッドプールを使うと複数のファイルを複数のコアで同時に変換できます。

```python
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from document_svg import convert

SOURCE = Path("documents")
TARGET = Path("preview")
files = [p for p in SOURCE.rglob("*") if p.suffix.lower() in {".pdf", ".docx", ".xlsx", ".pptx"}]

def run(path: Path):
    # One folder per file, named with its extension (preview/q3/report.pdf/),
    # so report.pdf and report.docx do not share an output folder.
    out = TARGET / path.relative_to(SOURCE)
    return path, convert(path, out)

with ThreadPoolExecutor(max_workers=4) as pool:
    futures = [pool.submit(run, p) for p in files]
    for future in as_completed(futures):
        try:
            path, report = future.result()
        except (ValueError, OSError, RuntimeError) as error:
            print("failed:", error)
            continue
        flagged = [p["number"] for p in report["pages"] if p["warning_count"]]
        print(f"{path}: {report['page_count']} pages", f"check pages {flagged}" if flagged else "")
```

## 例: Jupyter でページを表示する {#jupyter}

```python
from IPython.display import SVG, display
from document_svg import preview

result = preview("slides.pptx", max_pages=5)
for page in result["pages"]:
    display(SVG(page["svg"]))
```

ページはセルの中に表示され、拡大してもぼやけません。docsvg は SVG にスクリプトや外部参照を書き込まないので、ノートブックは図を描くだけです。

## 例: FastAPI でアップロードのプレビュー API を作る {#fastapi}

`preview()` はパスから読み込むので、先にアップロードを一時ファイルに保存します。知らない人から届くファイルに対しては上限を下げ、イベントループをふさがないように変換をワーカースレッドで実行します。

```python
import tempfile
from pathlib import Path

from fastapi import FastAPI, HTTPException, UploadFile
from fastapi.concurrency import run_in_threadpool
from document_svg import preview

app = FastAPI()
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx"}

@app.post("/preview")
async def preview_upload(file: UploadFile):
    suffix = Path(file.filename or "").suffix.lower()
    if suffix not in ALLOWED:
        raise HTTPException(415, "Upload a PDF, Word, Excel or PowerPoint file.")
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        path.write_bytes(await file.read())
        try:
            result = await run_in_threadpool(
                preview, path,
                max_input_bytes=20 * 1024 * 1024,
                max_pages=50,
                max_total_svg_bytes=64 * 1024 * 1024,
            )
        except ValueError as error:          # invalid, unsupported or over a limit
            raise HTTPException(422, str(error))
    return {
        "pages": [{"number": p["number"], "svg": p["svg"], "warnings": p["warnings"]} for p in result["pages"]],
        "needs_review": result["needs_review"],
    }
```

ページ側では、[Web ページにページを表示する](web.md)のとおり、各 `svg` を Blob URL 経由で `<img>` に表示します。SVG のテキストを HTML に直接挿入しないでください。

## 例: Web サイト用に SVG を整理する {#transform}

```python
from pathlib import Path
from document_svg import transform

raw = Path("preview/report/page-0001.svg").read_text(encoding="utf-8")
small = transform(raw, minify=True, precision=2, remove_metadata=True)
Path("site/report.svg").write_text(small, encoding="utf-8")

icon = transform(Path("logo.svg").read_bytes(), monochrome="#111827", responsive=True)  # bytes in, bytes out
```

| オプション | 何をするか |
|---|---|
| `minify=True` | コメントと余分な空白を取り除きます。 |
| `precision=2` | 座標を小数点以下 2 桁に丸めます（0〜12）。 |
| `remove_metadata=True` | `<metadata>`、`<desc>`、`data-*` 属性を取り除きます。 |
| `monochrome="#111827"` | すべての塗りと線を 1 色で塗ります。 |
| `responsive=True` | 固定の幅と高さを外し、SVG がコンテナいっぱいに広がるようにします。 |
| `clean_paths=True` | 長さ 0 のパスセグメントと重複したクローズを取り除きます。 |
| `strip_empty_groups=True` | 何も描画しないグループを取り除きます。 |
| `style_classes=True` | 繰り返し使われる fill・stroke・フォントの属性を `<style>` の規則 1 つずつにまとめます。描画は同じですが、CSS ではなく属性を読むツールではそのスタイルが失われます。 |

## 例: SVG のページを PowerPoint に戻す {#reverse}

```python
from document_svg import convert, reverse

convert("contract.pdf", "work/contract")
report = reverse("work/contract", "contract-review.pptx")
print(report["output_format"], report["page_count"], report["warnings"])
```

SVG の各ページが、ページのベクター画像を 1 枚載せたスライドになり、レビュー担当者が書き込みできます。元の文書構造（段落、表、数式）は再構築されません。レポートの警告にもそのことが記録されます。

代わりに編集できる図形とテキストボックスがほしいときは、`editable=True` を渡します（PPTX、DOCX、XLSX、draw.io のみ）。レポートに `editable` が加わります。

```python
report = reverse("work/contract", "contract-editable.pptx", editable=True)
summary = report["editable"]
print(summary["shapes"], summary["text_boxes"], summary["element_pictures"])
print(summary["picture_reasons"])  # what stayed a picture, and why
```

位置とフォントは近似で、元のスタイルやレイアウトはやはり戻りません。[編集できる図形とテキスト](cli.md#reverse-editable)を見てください。

## エラー {#errors}

| 例外 | 発生するとき | メッセージの例 |
|---|---|---|
| `ValueError` | 入力が不正または未対応のとき、出力フォルダが空でないとき、安全のための上限に達したとき。 | `safety limit exceeded: input is 54310 bytes; maximum is 10 bytes` |
| `OSError` | ファイルを読み書きできなかったとき。 | `I/O error: No such file or directory (os error 2)` |
| `RuntimeError` | それ以外。PDF、ZIP、XML の構造が壊れている場合など。 | |

```python
from document_svg import preview

try:
    result = preview(path, max_input_bytes=20 * 1024 * 1024)
except ValueError as error:
    message = str(error)
    if message.startswith("safety limit exceeded"):
        ...  # tell the user the file is too large
    else:
        ...  # not a supported or valid file
except OSError:
    ...  # the file disappeared or cannot be read
```

## スレッド、プロセス、メモリ {#performance}

- 1 つの変換は 1 コアを使い、PDF のページ用に `jobs` 個のワーカーが加わります。スレッドプールで複数の変換を実行すると並列に動きます。
- 大きなファイルは 1 ページずつ変換するので、メモリ使用量はファイル全体ではなく最も大きいページで決まります。レポートの `largest_page_ir_bytes` で、そのページのサイズがわかります。
- 長時間動くサービスでは、`max_input_bytes`、`max_pages`、`max_total_svg_bytes` をマシンに見合った低い値に保ち、サイズを固定したプールで変換を実行してください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** ファイルが入っているフォルダに対しては、`convert()` は何も書き込む前に `ValueError` を送出します。

> [!WARNING]
> **パッケージとモジュールは名前が違う。** インストールするのは `document-svg`、import するのは `document_svg` です。`No module named 'document_svg'` は、パッケージが別の環境に入っているという意味です。

> [!WARNING]
> **SVG のテキストを HTML に直接挿入しない。** 各ページは `<img>` で表示し、`preview()` のテキストには Blob URL を使ってください。[Web ページにページを表示する](web.md#safety)を見てください。

> [!WARNING]
> **アップロードには上限を下げる。** デフォルト値は信頼できるファイル向けです。知らない人から届くファイルには、[FastAPI の例](#fastapi)のように `max_input_bytes`、`max_pages`、`max_total_svg_bytes` を設定してください。

> [!WARNING]
> **`jobs` で速くなるのは PDF だけ。** ほかのフォーマットは 1 ページずつ変換するので、`jobs` は効果がありません。

## 関連ページ {#related}

- [リファレンス: Python](https://ryusui-hiro.github.io/document-svg/reference.html#python): すべての関数、オプション、戻り値の型。
- [変換レポートの読み方](reports.md): `convert()` と `preview()` が返す辞書のフィールド。
- [Web ページにページを表示する](web.md): ページを安全に画面に表示します。
- [Node.js](node.md): JavaScript と TypeScript から使う同じ API。
