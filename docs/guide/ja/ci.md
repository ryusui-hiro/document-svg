# CI と GitHub Actions

document-svg は、プルリクエストで変更された文書をレビュー担当者が目で見られるページに変え、どの CI ジョブにも信頼できる `docsvg` コマンドを用意します。

リポジトリにある文書はレビューしにくいものです。`pricing.pptx` を変更したプルリクエストには「binary file changed」としか表示されません。このガイドでは両方を説明します。

## 始める前に {#before}

- Actions を有効にした GitHub リポジトリ、またはシェルを実行できる何らかの CI システム。
- プルリクエストにコメントするには、`pull-requests: write` の権限を持つワークフロー。


## ワークフローに docsvg をインストールする {#setup}

`setup-docsvg` アクションは、リリース版をダウンロードしてチェックサムを検証し、`docsvg` を `PATH` に追加します。Rust のツールチェーンは不要です。

```yaml
jobs:
  previews:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
        with:
          version: latest        # or a release such as 2.1.0
      - run: docsvg docs/handbook.pdf --output previews/handbook
      - uses: actions/upload-artifact@v4
        with:
          name: previews
          path: previews
```

| 入力 | デフォルト | 意味 |
|---|---|---|
| `version` | `latest` | インストールするリリースです。出力が気づかないうちに変わっては困る場合は、固定してください（たとえば `2.1.0`）。 |
| `destination` | `$RUNNER_TEMP/docsvg-bin` | 実行ファイルを置くフォルダです。 |
| `token` | `github.token` | リリースのダウンロードに使うトークンです。 |

アクションの出力は `docsvg-path` と `version` です。

> [!TIP]
> 依存するワークフローでは、ほかのサードパーティのアクションと同じく、`@main` ではなくコミットでアクションを固定してください。

## プルリクエストで変更された文書をプレビューする {#preview}

再利用可能な `document-preview` ワークフローは、プルリクエストで変更された PDF、PowerPoint、Excel、Word、draw.io のファイルを見つけて、それぞれを変換し、まとめのコメントを投稿します。ページは artifact として添付されます。

```yaml
# .github/workflows/document-preview.yml in your repository
name: Document preview
on:
  pull_request:
    paths: ['**.pdf', '**.pptx', '**.xlsx', '**.docx', '**.drawio']

jobs:
  preview:
    uses: ryusui-hiro/document-svg/.github/workflows/document-preview.yml@main
    permissions:
      contents: read
      pull-requests: write
    with:
      max-documents: 20
      comment: true
```

| 入力 | デフォルト | 意味 |
|---|---|---|
| `docsvg-version` | `latest` | インストールするリリースです。 |
| `max-documents` | `20` | 1 回の実行で変換する、変更された文書の最大数です。 |
| `comment` | `true` | レポートをプルリクエストのコメントとして投稿します。 |

代わりに自分でステップを組む場合は、`setup-docsvg` のあとに `document-preview` アクションを使います。入力は `base`（必須。ベースのリビジョン）、`head`（デフォルト `HEAD`）、`output`（デフォルト `document-svg-preview`）、`summary`（デフォルト `preview-report.md`）、`max-documents` です。出力は `report` と `document-count` です。

## 図をソースと同期させる {#sync}

リポジトリで図をコード（Mermaid、Graphviz DOT、D2、PlantUML、draw.io）として管理している場合、CI で SVG を描き直し、誰かが描き直し忘れていたら失敗させられます。

```yaml
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
      - name: Redraw diagrams
        run: |
          for f in docs/diagrams/*.{mmd,dot,d2,drawio}; do
            [ -e "$f" ] || continue
            name=$(basename "${f%.*}")
            rm -rf "/tmp/$name"
            docsvg "$f" --output "/tmp/$name" --no-metadata
            cp "/tmp/$name/page-0001.svg" "docs/diagrams/$name.svg"
          done
      - name: Fail if a diagram is out of date
        run: git diff --exit-code -- docs/diagrams
```

`--no-metadata` を付けると、ソースのパスと変換器のバージョンが SVG に入らないので、図が変わったときだけ出力が変わります。

## 近似があればビルドを失敗させる {#gate}

`conversion.json` には、正確に描画できなかったものが記録されています。人が確認すべき文書があれば、ジョブを止められます。

```bash
docsvg release-notes.docx --output out/notes
jq -e '[.warnings[], .pages[].warnings[]] | length == 0' out/notes/conversion.json \
  || { echo "::warning::release-notes.docx has approximated content"; exit 1; }
```

## GitHub Copilot coding agent {#copilot}

Copilot の coding agent は、`copilot-setup-steps.yml` ワークフローで環境を準備します。ここにセットアップのアクションを追加すると、エージェントが作業中に `docsvg` を実行できます。

```yaml
# .github/workflows/copilot-setup-steps.yml
name: Copilot setup steps
on: workflow_dispatch
jobs:
  copilot-setup-steps:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
```

## ほかの CI システム {#other}

シェルが動く環境ならどこでも、[インストール](installation.md#cli-release)と同じように、ランナー向けのリリース版をダウンロードし、`SHA256SUMS` で検証して展開します。Python や Node.js のパイプラインでは、`pip install document-svg` または `npm install document-svg` だけで足ります。どちらも変換器を含み、実行時にネットワークを必要としません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **`latest` は知らないうちに変わる。** 出力が気づかないうちに変わっては困る場合は、`version` を `2.1.0` のようなリリースに固定し、アクションもコミットで固定してください。

> [!WARNING]
> **コミットする SVG には `--no-metadata` が必要。** 付けないと、ソースのパスと変換器のバージョンが各 SVG に保存されるので、バージョンが変わっただけで図が変わります。[図をソースと同期させる](#sync)を見てください。

> [!WARNING]
> **コメントには権限が必要。** `document-preview` ワークフローは、`pull-requests: write` があるときだけレポートを投稿します。

> [!WARNING]
> **大きなプルリクエストには上限がある。** `max-documents`（デフォルト 20）は、1 回の実行で変換する、変更された文書の数を制限します。

## 関連ページ {#related}

- [インストール](installation.md#cli-release): どの CI システムでも、リリース版をダウンロードして検証します。
- [変換レポートの読み方](reports.md#acting): 人が確認すべきページをスクリプトで判断します。
- [ダイアグラム](diagrams.md#docs): 図のソースを残し、SVG を公開します。
- [コマンドライン](cli.md): ジョブで実行できるすべてのコマンド。
