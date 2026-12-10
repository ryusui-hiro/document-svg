# 変換結果を保存して参照する

`docsvg library` は、変換したファイルを 1 件ずつ専用のフォルダに保存し、元のファイルが何だったかを記録して、タイトル・タグ・元ファイルの中身で探し出せるようにします。

同じ資料を何度も変換するとき、ページをメモや Web ページから参照するとき、AI アシスタントに前の変換結果を使い回させたいときに使います。1 回きりの変換なら、これまでどおり `docsvg report.pdf --output preview/report` のほうが手軽です。

![library add でファイルを追加すると、中身・設定・docsvg の版から ID を決め、entries/<id>/ に 1 回だけ変換し、次からはそのフォルダを再利用する。list・find・show で探し、path でページのパスを得て参照し、export と reverse で書き出しや Office への書き戻しをする。AI アシスタントは先にライブラリを確認する](../../../site/assets/diagrams/library.ja.svg)

## 始める前に {#before}

- `docsvg` 2.1.0 以降が `PATH` に入っていること。[インストール](installation.md#cli)を見てください。
- ほかの準備はいりません。ライブラリのフォルダは、最初にファイルを追加したときに作られます。

## ファイルを追加する {#add}

```bash
docsvg library add report.pdf --tag finance
```

```text
added 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
~/.local/share/document-svg/library/entries/61f0eae33ad95c45
```

1 行目がエントリーです。ID、変換した日時、形式、ページ数、タイトル、タグが並びます。2 行目はページが入っているフォルダです。

同じコマンドをもう一度実行しても、変換は行われません。

```text
already in the library: 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
```

次の 3 つがすべて同じときに、既存のエントリーを再利用します。

- **ファイルの中身（バイト列）。** 名前を変えたコピーや移動したファイルは同じエントリーです。1 バイトでも変わったファイルは別のエントリーになります。
- **描画が変わる設定：** `--precision`、`--no-metadata`、`--outline-embedded-pdf-text`、`--embed-drawio-source`、`--raster-tones`、`--raster-fidelity`、`--svgz`、`--stencils`。ステンシルファイルを編集した場合も含みます。`--jobs` と `--max-*` の上限は含みません。これらは変換が成功するかどうかを決めるだけで、描かれる内容は変えないためです。
- **docsvg の版。** 更新後は、同じファイルでも新しい版で描いた別のエントリーになります。古いエントリーは削除するまで残ります。

| オプション | 使う場面 |
|---|---|
| `--title "第3四半期報告"` | 一覧に出す名前をファイル名以外にしたいとき。既定のタイトルはファイル名です。 |
| `--tag finance` | あとで分野ごとに探したいとき。複数付けるときは繰り返します。 |
| `--keep-source` | 元のファイルが移動・削除されるかもしれないとき。エントリーの `source/` にコピーを残します。 |
| `--refresh` | それでも変換し直したいとき（ステンシルを手で直した後など）。エントリーを置き換えます。タイトルとタグは引き継ぎます。 |
| `--json` | スクリプトで結果を読むとき。エントリー、フォルダ、再利用したかどうか、変換レポートを出力します。 |

`docsvg` の変換オプションは、`--stencils aws.xml` や `--raster-tones 1` など、すべて `library add` でも使えます。

## ライブラリの場所 {#location}

| | フォルダ |
|---|---|
| Linux と macOS | `$XDG_DATA_HOME/document-svg/library`（既定は `~/.local/share/document-svg/library`） |
| Windows | `%LOCALAPPDATA%\document-svg\library` |
| どのシステムでも | 環境変数 `DOCSVG_LIBRARY`、またはコマンドごとの `--library DIR` |

```text
library/
  entries/
    61f0eae33ad95c45/
      entry.json          何のファイルで、どこから来たか
      conversion.json     変換レポート
      page-0001.svg
      page-0002.svg
      source/report.pdf   --keep-source のときだけ
```

- エントリーのフォルダは、通常の docsvg の出力フォルダと同じ形です。`docsvg reverse` をはじめ、出力フォルダを読むものならそのまま読めます。
- `entry.json` には、タイトル、タグ、元ファイルの名前・パス・サイズ・SHA-256、設定、docsvg の版、変換日時、ページ数、警告の数、ページのファイル名が入ります。
- 索引ファイルはありません。一覧は毎回すべての `entry.json` を読んで作ります。エントリーのフォルダを別のライブラリにコピーしたり、手で削除したりしても、修復の手順はいりません。
- Linux と macOS では、変換した資料が私的なものである場合に備えて、ライブラリと `entries/` を本人だけが読める権限（700）で作ります。

## 変換したものを探す {#find}

```bash
docsvg library list                 # すべて、新しい順
docsvg library list finance         # タイトル・ファイル名・形式・タグに "finance" を含むもの
docsvg library find report.pdf      # このファイルと同じ中身から変換したものはあるか
docsvg library show 61f0            # 1 件と、全ページのパス
```

- ID は、そのエントリーだけに当てはまる限り、先頭 4 文字以上に短縮できます。
- `find` は、ライブラリにないファイルなら終了コード 1 を返すので、スクリプトで判定できます（`docsvg library find report.pdf >/dev/null || docsvg library add report.pdf`）。`library add` 自体も同じ確認をするので、変換せずに有無だけ知りたいときに使います。
- `path`、`edit`、`export`、`remove` 以外のコマンドは `--json` を受け付けます。

## ページを参照する {#reference}

`library path` は、エントリーのフォルダか、1 ページの絶対パスを表示します。

```bash
docsvg library path 61f0             # フォルダ
docsvg library path 61f0 --page 2    # .../entries/61f0eae33ad95c45/page-0002.svg
```

メモにページを載せるときに使います。

```bash
page=$(docsvg library path 61f0 --page 1)
echo "![第3四半期報告 1 ページ]($page)" >> notes.md
```

ライブラリ内のパスは、自分のメモやツールで使うのに向いています。公開・共有するものでは、ライブラリの場所が変わってもリンクが切れないよう、先にページを書き出してください。

```bash
docsvg library export 61f0 --output site/report
```

`site/` 内のページからは次のように参照できます。

```html
<img src="report/page-0001.svg" alt="第3四半期報告 1 ページ">
```

`export` は、ページと `conversion.json` を新しいフォルダか空のフォルダにコピーします。スライドなど別の形式にしたいときは、エントリーのフォルダを `docsvg reverse` に渡します。

```bash
docsvg reverse "$(docsvg library path 61f0)" --output report.pptx
```

## スクリプトから使う {#json}

```bash
docsvg library add report.pdf --json | jq -r '.directory'
docsvg library list --json | jq -r '.[] | select(.warning_count > 0) | .id'
```

エントリーのオブジェクトは `entry.json` と同じ項目を持ちます。Rust からは `document_svg::library::Library` で同じ操作ができます。

## 名前を変える・タグを付ける・削除する {#edit}

```bash
docsvg library edit 61f0 --title "第3四半期報告" --tag board --untag draft
docsvg library remove 61f0
```

`remove` はエントリーのフォルダをページごと削除します。元のファイルや、書き出したものには触れません。

## 注意点 {#pitfalls}

- **警告はエントリーに残ります。** レポートに警告があるエントリーは、`list` に `N warning(s)` と表示されます。見た目が完全に再現されている保証はないという意味なので、使う前にエントリー内の `conversion.json` を確認してください。
- **元ファイルのパスは記録であって、リンクではありません。** `entry.json` には追加した時点のパスが残ります。ファイルを移動しても、`find` は中身で見つけます。
- **更新するとエントリーが増えます。** docsvg を更新すると、1 つのファイルに 2 つのエントリーが並ぶことがあります。古いほうが不要になったら削除してください。
- **ライブラリは 1 人で使うものです。** 同じファイルの `add` を同時に 2 回実行しても安全で、どちらか一方がエントリーとして残ります。チームで使うなら、[ジョブキューのレシピ](recipe-queue.md)のように共有の保存先に変換してください。
- **書き出したものは非公開になりません。** `export` や `reverse` で作ったコピーは、指定したフォルダの通常の権限になります。

## 関連ページ {#related}

- [コマンドライン](cli.md)：ライブラリを使わない変換、すべてのオプション、`reverse` と `transform`。
- [変換レポートの読み方](reports.md)：`conversion.json` の中身。
- [AI アシスタント](installation.md#assistants)：変換の前にライブラリを確認する、Claude Code と Codex のプラグインの入れ方。
