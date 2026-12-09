# サーバーレス関数

S3 バケットにアップロードされた文書を 1 つずつ変換し、そのページをレポートと一緒に 2 つ目のバケットに書き込む AWS Lambda 関数です。同じコードは、Linux 上の Python ランタイムと書き込める `/tmp` がある関数プラットフォームならどこでも動きます。ページの最後では、[Docker のレシピ](recipe-docker.md)のコンテナを実行する Cloud Run を扱います。

## 関数 {#code}

```python
# handler.py — an S3 "object created" trigger that writes each page back to S3
import os
import tempfile
import urllib.parse
from pathlib import Path

import boto3
from document_svg import convert   # loaded once per container, during the cold start

s3 = boto3.client("s3")
PAGES_BUCKET = os.environ["PAGES_BUCKET"]
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx", ".drawio", ".bpmn"}


def handler(event, context):
    results = []
    for record in event["Records"]:
        bucket = record["s3"]["bucket"]["name"]
        key = urllib.parse.unquote_plus(record["s3"]["object"]["key"])
        suffix = Path(key).suffix.lower()
        if suffix not in ALLOWED:
            results.append({"key": key, "skipped": "unsupported type"})
            continue

        # /tmp is the only writable folder, and it survives between warm invocations:
        # a TemporaryDirectory is removed again even when the conversion fails.
        with tempfile.TemporaryDirectory(dir="/tmp") as folder:
            source = Path(folder) / f"source{suffix}"
            s3.download_file(bucket, key, str(source))
            out = Path(folder) / "pages"
            try:
                report = convert(source, out, jobs=os.cpu_count() or 1,
                                 max_input_bytes=200 * 1024 * 1024, max_pages=500)
            except (ValueError, RuntimeError) as error:
                # A bad or oversized file will fail the same way on every retry: record it.
                results.append({"key": key, "error": str(error)})
                continue
            prefix = f"{key}.pages"
            for page in report["pages"]:
                s3.upload_file(str(out / page["svg"]), PAGES_BUCKET, f"{prefix}/{page['svg']}",
                               ExtraArgs={"ContentType": "image/svg+xml"})
            s3.upload_file(str(out / "conversion.json"), PAGES_BUCKET, f"{prefix}/conversion.json",
                           ExtraArgs={"ContentType": "application/json"})
        results.append({"key": key, "pages": report["page_count"], "version": report["version"]})
    return results
```

## パッケージにする {#package}

Lambda は Linux で動くので、どのマシンでビルドする場合でも、Linux 向けの wheel をパッケージにインストールします。関数のアーキテクチャに合わせて選んでください。

```bash
python -m pip install --platform manylinux_2_28_x86_64 --only-binary=:all: \
  --python-version 3.12 --implementation cp --target package document-svg
cp handler.py package/
cd package && zip -qr ../function.zip . && cd ..
```

Arm（Graviton）の関数には `manylinux_2_28_aarch64` を使います。zip はおよそ 13 MB で、展開するとおよそ 30 MB になり、Lambda の上限に十分収まります。`boto3` は Lambda の Python ランタイムに含まれているので、パッケージに入れる必要はありません。

関数は次のように設定します。

| 設定 | 値 |
|---|---|
| ランタイム | `python3.12` 以降 |
| ハンドラー | `handler.handler` |
| 環境変数 | `PAGES_BUCKET` = ページを置くバケット |
| メモリ | 数百ページの文書には 2048 MB 以上。CPU はメモリに比例して増えます |
| タイムアウト | 最も大きな文書が終わるだけの長さ。たとえば 5 分 |
| エフェメラルストレージ（`/tmp`） | 最も大きな入力とそのページを合わせた量の 2 倍以上。デフォルトは 512 MB です |
| トリガー | アップロード用バケットの S3 イベント「All object create events」 |

## 返ってくるもの {#output}

3 つのアップロード（名前に空白を含む Word ファイル、壊れた PDF、テキストファイル）を含むテストイベントでは、次の結果が返ります。

```json
[
  {"key": "inbox/Q3 report.docx", "pages": 2, "version": "2.1.0"},
  {"key": "inbox/broken.pdf", "error": "PDF error: couldn't parse input: invalid file header"},
  {"key": "inbox/notes.txt", "skipped": "unsupported type"}
]
```

そして、ページ用のバケットには次のものが入ります。

```text
inbox/Q3 report.docx.pages/conversion.json
inbox/Q3 report.docx.pages/page-0001.svg
inbox/Q3 report.docx.pages/page-0002.svg
```

これはローカルで、S3 エミュレーターに対してそのイベントで `handler()` を呼び出して実行したものです。このガイドのために AWS へのデプロイはしていません。

## コールドスタート {#cold-start}

- `import document_svg` は `handler()` の中ではなく、ファイルの先頭に書いてください。そうすると、モジュールはコールドスタートのときに一度だけ読み込まれ、ウォームな呼び出しではそれが再利用されます。ローカルでは import におよそ 12 ms かかります。Lambda では、最初の読み込みでパッケージからモジュールを読む時間も加わります。
- 変換器は呼び出しの間で状態を持たないので、ウォームなコンテナでも、新しいコンテナとまったく同じように次のファイルを変換します。
- 対話的な機能でコールドスタートが問題になる場合は、プロビジョニングされた同時実行で関数をウォームに保つか、[Docker のレシピ](recipe-docker.md)の常時稼働するサービスを使ってください。

## 落とし穴 {#pitfalls}

- **Python 3.12 以降のランタイムを使ってください。** これらは Amazon Linux 2023 で動きます。`python3.11` 以前のランタイムは Amazon Linux 2 で動き、その glibc 2.26 は `manylinux_2_28` の wheel には古すぎるので、import に失敗します。
- **ページは別のバケットに書き込んでください。** 関数を起動するバケットに書き戻すと、ページごとに関数がもう一度起動します。（ハンドラーは `.svg` のファイルを飛ばしますが、起動のたびに料金がかかります。）
- **`/tmp` はウォームな呼び出しの間で残ります。** 削除しなかったものは残り続け、容量を埋めていきます。`TemporaryDirectory` なら、失敗したものを含め、ファイルごとに後片付けをします。
- **S3 のキーは URL エンコードされて届きます。** `Q3 report.docx` は `Q3+report.docx` として届きます。`unquote_plus()` で元に戻します。
- **不正なファイルで例外を投げないでください。** S3 は関数を非同期で呼び出し、Lambda は失敗した呼び出しを 2 回再試行します。壊れたファイルは毎回同じように失敗するので、ハンドラーはエラーを記録して処理を続けます。本当のインフラのエラー（S3 が使えないなど）は例外を投げたままにして、再試行されるようにしてください。
- **API Gateway の関数からページを返さないでください。** Lambda の同期レスポンスは 6 MB までで、細かいページがいくつかあればそれを超えます。ここでのようにページを保存し、その場所を返してください。

## Cloud Run {#cloud-run}

Cloud Run では、[Docker のレシピ](recipe-docker.md)のコンテナをそのまま実行できます。

```bash
gcloud run deploy docsvg-preview --source . --memory 2Gi --cpu 2 --concurrency 4 --timeout 300
```

- `--concurrency 4` は FastAPI アプリの 4 スレッドのプールに合わせたものです。これで Cloud Run は、1 つのインスタンスの中に 5 つ目の変換を並ばせる代わりに、別のインスタンスを起動します。
- コンテナのファイルシステムはメモリ上にあるので、一時的に保存したアップロードは `--memory` に含まれます。Web 向けのレシピが `convert()` ではなく `preview()` を使うのは、それ以外に何も書き込まないからです。
- デフォルトのリクエストベースの課金では、インスタンスに CPU が確実に割り当てられるのはリクエストを処理している間だけです。レシピのように変換はリクエストの中で行うか、レスポンスのあとも続けるべき処理には [ジョブキューのレシピ](recipe-queue.md)を使ってください。
