# コマンドライン

`docsvg` コマンドは、1 回の実行で 1 つのファイルを、ページごとに 1 つの SVG とレポートに変換します。

このガイドでは、日常的に使うコマンド、よく使うオプション、多数のファイルの変換、SVG から Office などのフォーマットへの書き戻し、SVG の整理を説明します。すべてのオプションは[リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html#cli)に載っています。

## 始める前に {#before}

- `docsvg` がインストールされ、`PATH` に入っていること。`docsvg --version` でバージョンが表示されます。[インストール](installation.md#cli)を見てください。
- 変換ごとに、出力用の新しいフォルダか空のフォルダ。

## ファイルを変換する {#convert}

```bash
docsvg report.pdf --output preview/report
```

- フォーマットはファイルの拡張子で判断します。拡張子がない場合や汎用的な拡張子（`.xml`、`.json`、`.txt`）の場合は、ファイル先頭のバイトも見て判断します。
- `--output` には、新しいフォルダか空のフォルダを指定します。docsvg はファイルを上書きも削除もしません。フォルダに何か入っていれば、書き込む前に停止します。
- 成功するとステータス 0 で終了します。失敗するとステータス 1 で終了し、問題を標準エラー出力に表示します。`Caused by:` の行は、エラーの種類で始まります。種類は `invalid input`、`unsupported input`、`safety limit exceeded`、`I/O error` のいずれかです。

```text
Error: failed to convert report.pdf into preview/report

Caused by:
    invalid input: output directory must be empty
```

試す前にフォーマットに対応しているかを確認するには、次のようにします。

```bash
docsvg formats dxf --details
docsvg formats "visio" --lang ja
```

## よく使うオプション {#options}

| オプション | 使う場面 |
|---|---|
| `--jobs 4` | PDF のページ数が多いとき。指定した数のページを同時に変換します。ほかのフォーマットは 1 ページずつ変換します。 |
| `--max-pages 20` | サムネイル用など、最初の数ページだけが必要なとき。 |
| `--precision 2` | ファイルを小さくしたいとき。ページ上の位置を小数点以下 5 桁ではなく 2 桁にします。拡大して描くグループの中では桁を増やし、縮小して描くグループの中では減らすので、描かれる位置の精度は変わりません。 |
| `--no-metadata` | 元のファイル名と変換器のバージョンを各 SVG に保存したくないとき。 |
| `--svgz` | gzip で圧縮した `page-NNNN.svgz` ファイルが欲しいとき。大きさは約 3 分の 1 になります。 |
| `--json` | スクリプトで結果を読むとき。完全なレポートを `conversion.json` に書き出すのに加えて、標準出力にも表示します。 |
| `--stencils shapes.xml` | draw.io の図がカスタムの図形ライブラリを使っているとき。ライブラリがないと、その図形はラベル付きの四角形で描画されます。 |
| `--embed-drawio-source` | SVG をもう一度 draw.io で開いて、編集できる図として使いたいとき。 |
| `--outline-embedded-pdf-text` | PDF の埋め込みフォントを正確な見た目で出す必要があり、テキストを選択できなくてもよいとき。フォントのライセンスがこれを許しているか確認してください。 |

安全のための上限（`--max-input-mib`、`--max-entry-mib`、`--max-xml-events`）は、大きすぎるファイルや悪意のあるファイルを止めます。信頼できないアップロードに対しては値を下げてください。扱いにくいファイルを 1 つ通すためだけに上げることはしないでください。

## スクリプトで結果を読む {#json}

```bash
docsvg slides.pptx --output out/slides --json > report.json
jq '.page_count, [.pages[] | select(.warning_count > 0) | .number]' report.json
```

これでページ数と、警告があるページの番号が表示されます。出力フォルダの `conversion.json` にも同じ内容が入っています。

## 多数のファイルを変換する {#batch}

docsvg は 1 回の実行で 1 つの入力しか受け取らないので、フォルダを変換するにはループを使います。各ファイルには、ファイル名にちなんだ出力フォルダを用意します。

```bash
for f in documents/*.{pdf,docx,xlsx,pptx}; do
  [ -e "$f" ] || continue
  docsvg "$f" --output "preview/$(basename "${f%.*}")" || echo "failed: $f" >&2
done
```

PowerShell では次のようにします。

```powershell
Get-ChildItem documents -Include *.pdf,*.docx,*.xlsx,*.pptx -Recurse | ForEach-Object {
  docsvg $_.FullName --output "preview/$($_.BaseName)"
}
```

すべてのコアを使うには、複数の変換を同時に実行します。GNU parallel や xargs を使う場合は次のとおりです。

```bash
ls documents/*.pdf | xargs -P 4 -I{} sh -c 'docsvg "$1" --output "preview/$(basename "$1" .pdf)"' _ {}
```

1 つのファイルが失敗しても、ほかのファイルの変換は止まりません。終了ステータスや `failed:` の行を見て、確認が必要なファイルを探してください。

## SVG を別のフォーマットに書き戻す {#reverse}

`docsvg reverse` は、SVG のページを別のフォーマットのファイルにまとめます。出力ファイルの拡張子でフォーマットが決まります。

```bash
docsvg reverse out/slides --output slides-copy.pptx    # one slide per SVG page
docsvg reverse out/report --output report.pdf
docsvg reverse diagram.svg --output diagram.drawio
docsvg reverse plan.svg --output plan.dxf
docsvg reverse page-0001.svg --output page.png
```

- PowerPoint、Word、Excel、PDF、draw.io、HTML では、ページの入ったフォルダが 1 つの複数ページのファイルになります。PNG、WebP、DXF、STL、コードなど、ほとんどのほかのフォーマットは SVG をちょうど 1 つだけ受け取ります。
- Office 形式の出力では、各ページはベクター画像になります。元のスライドレイアウト、段落、セルの数式は再構築されません。画像の上に描き込んだり、サイズを変えたり、周りにテキストを追加したりはできます。
- `--embed-drawio-source` を付けて作った SVG は、`reverse … .drawio` で編集できる図形として戻ります。それ以外の SVG は、図の中の画像になります。

## SVG を整理・縮小・圧縮する {#transform}

```bash
docsvg transform page-0001.svg --output small.svg --minify --precision 2 --remove-metadata
docsvg transform logo.svg --output logo-dark.svg --monochrome "#e5e7eb"
docsvg transform chart.svg --output chart-fluid.svg --responsive
docsvg transform page-0001.svg --output page-0001.svgz      # gzip it
docsvg transform page-0001.svgz --output page-0001.svg      # and back
cat input.svg | docsvg transform - --output - --minify > out.svg
```

> [!NOTE]
> 出力ファイル名のほかにオプションを指定しなければ、`transform` は SVG と SVGZ を切り替えるだけで、SVG 自体はバイト単位で同じまま残します。

`docsvg` が書くページは最初から詰めて書かれているので、`--minify` で減るのは主にインデントです。パスデータは同じ形を描くいちばん短い命令で書きます。相対と絶対の短いほうを選び、水平・垂直の線は `H` と `V` にし、続く同じ命令の文字は省きます。`stroke-width="1"` や `fill-opacity="1"` のような既定値の属性と、何も変えない transform は書きません。1 つのテキストの文字位置は 1 つの `x` リストにまとめます。描画結果は同じで、テキストは選択できるまま、id、`data-*` 属性、レイヤー、埋め込んだ draw.io のソースも残ります。ほかのプログラムが作った SVG には `transform` はこの書き方を当てはめません。パスデータが変わるのは `--precision` と `--clean-paths` を指定したときだけです。クリップは、間に何もなければクリップする要素自身に付け、PDF のパスの上下反転は各パスの `matrix(1 0 0 -1 …)` ではなく座標そのものに入れます。図のなかで繰り返すアイコンのように、1 ページに 2 回以上出てくる画像は `<defs>` に 1 回だけ書き、各コピーはそれぞれの id と `data-*` 属性を持つ `<use>` になります。ページの文字の多くが使うフォントファミリーとサイズはルートの `<svg>` に 1 回だけ書き、`xml:space="preserve"` は付けないと空白が変わる文字にだけ付けます。

`--style-classes` はさらに詰めます。繰り返し使われる `fill`・`stroke`・フォントの属性の組をそれぞれ `<style>` の規則 1 つにまとめ、要素には代わりに `class` を付けます。

```bash
docsvg transform sheet.svg --output sheet-small.svg --style-classes
```

描画は同じです。圧縮しない大きさが効く場面、たとえばプロンプトに入れる SVG や gzip なしで配信するファイルで使ってください。ワークシートや図はおよそ 5 分の 1 小さくなります。gzip 後に効くのは大きく繰り返しの多いページだけです（1 万行のワークシートや密な図で約 6 %）。小さなページでは gzip がもともと繰り返しを見つけるので、スタイルシートの分だけ少し大きくなります。既定ではオフです。CSS ではなく `fill="…"` などの属性を読むツールでは、`docsvg reverse` の通常の読み込みも含めて、このスタイルが失われます。すでに `<style>` 要素、`class` 属性、アニメーションを持つ SVG はそのまま残します。

## ほかのツールから使う {#integrations}

| ツール | 使い方 |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`。[CI と GitHub Actions](ci.md) を参照 |
| GitHub CLI | `./scripts/install-gh-extension.sh` の実行後に `gh docsvg convert report.pdf --output preview/report` |
| AI アシスタント | Claude Code と Codex のプラグインが `docsvg` を呼び出します。[AI プロンプト向けの SVG](ai.md) を参照 |

## よくあるエラー {#errors}

| `Caused by:` の行の始まり | 原因と対処 |
|---|---|
| `invalid input: output directory must be empty` | フォルダにすでにファイルがあります。新しいフォルダを使うか、このフォルダを空にしてください。 |
| `unsupported input` | フォーマットを判別できませんでした。拡張子を確認するか、`docsvg formats <extension>` を実行してください。 |
| `safety limit exceeded` | ファイルが上限を超えています。メッセージにどの上限かが書かれています。上げるのは、そのファイルを信頼できる場合だけにしてください。 |
| `I/O error` | 入力が存在しないか、フォルダに書き込めません。 |

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** docsvg はファイルを上書きも削除もしません。フォルダに何か入っていれば、書き込む前に `invalid input: output directory must be empty` で停止します。

> [!WARNING]
> **1 回の実行で入力は 1 つ。** 複数のファイルを変換するには、[多数のファイルを変換する](#batch)のように、それぞれに出力フォルダを用意してループします。

> [!WARNING]
> **安全のための上限を上げても解決にはならない。** `--max-input-mib`、`--max-entry-mib`、`--max-xml-events` は、大きすぎるファイルや悪意のあるファイルを止めます。信頼できないアップロードに対しては値を下げ、上げるのは信頼できるファイルのときだけにしてください。

> [!WARNING]
> **`--outline-embedded-pdf-text` はテキストを図形にする。** ページは PDF とまったく同じ見た目になりますが、テキストは選択できなくなります。フォントのライセンスがこれを許しているか確認してください。

> [!WARNING]
> **`reverse` は Office 文書を再構築しない。** PowerPoint、Word、Excel の出力では、各ページはベクター画像になります。元のレイアウト、段落、数式は再構築されません。[SVG を別のフォーマットに書き戻す](#reverse)を見てください。

## 関連ページ {#related}

- [リファレンス: コマンドライン](https://ryusui-hiro.github.io/document-svg/reference.html#cli): すべてのオプションとそのデフォルト値。
- [変換レポートの読み方](reports.md): `conversion.json` と `--json` の中身。
- [CI と GitHub Actions](ci.md): ワークフローで docsvg を実行し、変更された文書をプレビューします。
- [画像を SVG に](images.md): 写真やスキャン画像のトレースのオプション。
