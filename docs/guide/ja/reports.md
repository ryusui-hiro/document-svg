# 変換レポートの読み方

どの変換もページと一緒にレポートを返し、ページがいくつあるか、各ページの大きさ、正確に再現できなかったものをプログラムに伝えます。

このページでは、レポートのフィールドと、その値に応じた処理の書き方を説明します。

## 始める前に {#before}

- 確認する変換結果。どの[ガイド](cli.md)の方法で変換したものでもかまいません。例では、リポジトリのチェックアウトにあるサンプルのブックを使います。

## 例 {#example}

次のコマンドで、3 枚のシートを 5 ページに印刷するサンプルのブックを変換します。

```bash
docsvg samples/source/sample.xlsx --output out/workbook
```

`out/workbook/conversion.json` には、次のようなレポートが入ります。下に示すのは `scripts/make_samples.py` が `samples/svg/xlsx/` に書き出したもので、一部を省略しています。

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source": "samples/source/sample.xlsx",
  "source_format": "xlsx",
  "output_directory": "samples/svg/xlsx",
  "elapsed_ms": 41,
  "input_bytes": 14426,
  "page_count": 5,
  "largest_page_ir_bytes": 801924,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 841.89,
      "height_points": 595.28,
      "node_count": 1,
      "warning_count": 0,
      "warnings": [],
      "estimated_ir_bytes": 154739
    }
  ],
  "warnings": []
}
```

## レポートの出どころ {#where}

| 呼び出し方 | レポート |
|---|---|
| コマンドライン | 出力フォルダの `conversion.json`。`--json` を付けると標準出力に出ます |
| Python | `convert()` と `preview()` が返す `dict` |
| Node.js | `convert()` と `preview()` が返す Promise の結果のオブジェクト |
| Rust | `convert_path` が返す `ConversionReport`、`convert_bytes` が返す `ByteConversionReport` |

フィールドはどこでも同じです。Python では下の名前をそのまま使います。Node.js ではキャメルケース（`pageCount`、`widthPoints`）になります。

## 文書のフィールド {#document}

| フィールド | 意味 |
|---|---|
| `converter`, `version` | 常に `document-svg` と、レポートを書いたバージョンです。キャッシュしたページと一緒に保存しておくと、変換し直す時期がわかります。 |
| `source` | 渡した入力パスそのものです。 |
| `source_format` | 判別したフォーマットです。`pdf`、`xlsx`、`bpmn` などです。名前だけでなくファイルの中身も見て判別するので、名前を変えたファイルも正しく読み込めます。 |
| `output_directory` | ページを書き出した場所です（`preview()` にはありません）。 |
| `elapsed_ms` | 変換にかかった時間です。タイムアウトやダッシュボードに使えます。 |
| `input_bytes` | 入力のサイズです。 |
| `page_count` | 書き出したページ数です。 |
| `largest_page_ir_bytes` | 最も大きいページを描画している間に使ったメモリの推定値です。ワーカーのサイズを決めるのに使います。 |
| `warnings` | 文書全体に関する注意書きです。 |
| `needs_review` | Python と Node.js の `preview()` のみ。文書またはいずれかのページに警告があると `true` になります。 |

## ページのフィールド {#pages}

| フィールド | 意味 |
|---|---|
| `number` | ページ番号です。1 から始まります。 |
| `svg` | ページのファイル名です（`page-0001.svg`。`--svgz` を付けた場合は `.svgz`）。`preview()` では、代わりにマークアップそのものが `svg` に入ります。 |
| `width_points`, `height_points` | ポイント（1/72 インチ）単位のページサイズです。A4 縦は 595.28 × 841.89 です。SVG を読み込む前にサムネイルを並べるのに使えます。 |
| `node_count` | 最上位の描画要素の数です。 |
| `warning_count`, `warnings` | このページで近似したもの、簡略化したもの、省いたものです。 |
| `estimated_ir_bytes` | このページが使ったメモリの推定値です。 |

## 警告の意味 {#warnings}

警告は、変換器が正確に再現できなかったことを 1 つずつ説明する普通の文です。サンプルから例を挙げます。

- `ESRI ASCII Grid values use a deterministic continuous color ramp; data classification breaks and color tables are not read`
- `8 NODATA_VALUE cells were rendered transparent`
- `SVG pages are embedded as vector images; original document semantics are not reconstructed`（`reverse` の警告）
- `3 element(s) stayed pictures and are not editable: element with a filter (2), text along a path (1)`（`reverse --editable` の警告。そのレポートには、同じ数を持つ `editable` もあります）
- `nothing stayed a picture: everything drawn on the rebuilt pages is an editable PPTX object`（`reverse --editable` で、すべての要素を組み立て直せたとき）

警告は人が読むためのものです。文言はバージョンによって変わることがあるので、テキストで照合しないでください。どう処理するかは件数で決め、文そのものは結果を確認する人に見せてください。

使えるページを作れない変換は、警告を返す代わりにエラーで失敗します。[Python](python.md#errors)、[Node.js](node.md#errors)、[コマンドライン](cli.md#errors)の各ガイドにあるエラーの表を見てください。

## レポートに応じて処理する {#acting}

各ページの警告だけでなく、文書全体の `warnings` も確認します。たとえば SXF で用紙サイズがないシートは出力されず、文書全体にだけ警告が出ることがあります。次の Python の例で一覧にするのは**ページの警告だけ**です。

```python
from document_svg import preview

result = preview("contract.pdf", max_pages=200)

flagged = [p["number"] for p in result["pages"] if p["warning_count"]]
if flagged:
    print("Ask someone to check pages", flagged)
    for page in result["pages"]:
        for warning in page["warnings"]:
            print(f'  page {page["number"]}: {warning}')
```

CI では変換に失敗した時点で処理を止めます。続いて `jq -es` で、レポートが 1 件、出力が 1 ページ以上、ページ数が明細と一致し、文書にも各ページにも警告がないことを確認します。`-s` で入力全体を配列にまとめるので、正常なレポートが後ろに続いても最初の警告を見逃しません。

```bash
docsvg contract.pdf --output out --json > report.json || exit 1
jq -es '
  length == 1 and (.[0] |
    .converter == "document-svg" and .warnings == [] and
    (.pages | type == "array" and length > 0) and
    .page_count == (.pages | length) and
    all(.pages[]; .warning_count == 0 and .warnings == [])
  )
' report.json >/dev/null || {
  echo "Check report.json for warnings or invalid data" >&2
  exit 1
}
```

人に通知するだけなら `|| echo "Check the report"` でメッセージを表示できます。`echo` が成功すると終了コードが 0 になるため、CI では明示的に `exit 1` で終了します。

## レポートを残す {#keeping}

- `conversion.json` はページの隣に保存してください。小さなファイルで、どのバージョンがページを作ったか、何が欠けていたかを、あとで読む人に伝えられます。
- キャッシュを使い回す前に `version` を比べてください。新しいバージョンでは、ページをよりよく描画したり、新しいことについて警告したりすることがあります。
- `elapsed_ms` は実行のたびに変わります。レポートを Git にコミットして差分を安定させたい場合は、このフィールドを除いてください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **警告のテキストで照合しない。** 文言はバージョンによって変わることがあります。どう処理するかは件数で決め、文そのものは人に見せてください。

> [!WARNING]
> **エラーは警告ではない。** 使えるページを作れない変換はエラーで失敗し、レポートを書き出しません。[警告の意味](#warnings)を見てください。

> [!WARNING]
> **`needs_review` があるのは `preview()` だけ。** `conversion.json` と `convert()` の結果では、代わりに `warning_count` と `warnings` を数えてください。

> [!WARNING]
> **`elapsed_ms` は実行のたびに変わる。** コミットするレポートからは除いてください。そうしないと、変換のたびに変更として表れます。

## 関連ページ {#related}

- [document-svg の仕組み](concepts.md#warnings): 警告がどこから来るか。
- [コマンドライン](cli.md#json): シェルスクリプトでレポートを読みます。
- [Python](python.md#errors): 変換に失敗したときに送出される例外。
- [CI と GitHub Actions](ci.md#gate): 近似があればビルドを失敗させます。
