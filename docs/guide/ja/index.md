# document-svg ドキュメント

document-svg は、文書、図、図面、画像を SVG に変換します。1 ページを 1 ファイルとして出力し、処理はすべて手元のマシンで行います。ターミナル、Python、Node.js、Rust、ブラウザ、CI ジョブ、AI アシスタントから呼び出せます。このドキュメントでは、それぞれの環境でのインストール方法、よくある作業のやり方、仕組みを説明します。仕組みを知っておくと、変換結果がどうなるかを事前に見通せます。

> [!TIP]
> 初めて使う場合は、まず[機能の一覧](capabilities.md)を見てください。何を入力でき、何が出力されるかを 1 ページにまとめています。続けて[インストール](installation.md)と[クイックスタート](quickstart.md)を読んでください。どちらも 5 分ほどで終わります。

:::cards
- [機能の一覧](capabilities.md): 読み込めるファイルの種類、出力されるもの、Office や CAD に戻す方法、できないことをまとめています。
- [インストール](installation.md): コマンド、Python パッケージ、npm パッケージ、Rust クレートをインストールして動作を確認します。ソースからのビルドも扱います。
- [クイックスタート](quickstart.md): 最初のファイルを変換し、レポートを読み、ページを Web ページに表示します。
- [ハウツーガイド](cli.md): 1 つの作業ごとの実践ガイドです。一括変換、Web アプリ、ノートブック、CI、画像、AI プロンプトを扱います。
- [ファイル別ガイド](office.md): PDF と Office のファイル、図、CAD・PCB・3D のファイルがそれぞれ何になるか、どのオプションが効くかを説明します。
- [レシピ](recipes.md): そのまま使える組み込み例です。FastAPI、Flask、Next.js と Express のルート、Docker、AWS Lambda と Cloud Run、ジョブキュー、静的サイトのビルド、サムネイルを扱います。
- [コンセプト](concepts.md): 変換中に何が起きるか、警告が何を意味するか、document-svg が保証しないことは何かを説明します。
- [変換レポートの読み方](reports.md): `conversion.json` のすべてのフィールド、警告の意味、コードで警告に応じて処理する方法を説明します。
- [よくある質問](faq.md): プライバシー、ライセンス、フォント、スキャン画像、安全性、上限、スレッドについて短く答えます。
- [document-svg の内部](internals.md): コントリビューター向けです。処理の流れ、ページモデル、リポジトリの地図、フォーマットの追加方法を説明します。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): コマンド、Node.js、Python、Rust のすべての関数、オプション、デフォルト値、エラーの一覧です。
- [対応フォーマット](https://ryusui-hiro.github.io/document-svg/formats.html): 260 を超える入力フォーマットと、それぞれをどこまで忠実に描画できるかの一覧です。
:::

## 何に使えるか {#what}

| やりたいこと | 最初に読むページ |
|---|---|
| ターミナルやシェルスクリプトでファイルを変換する | [コマンドライン](cli.md) |
| アップロードされた PDF、Word、Excel、PowerPoint のファイルを Web アプリで表示する | [Node.js](node.md)、[Web ページにページを表示する](web.md) |
| Python スクリプト、ノートブック、FastAPI サービスでファイルを変換する | [Python](python.md) |
| Rust プログラムに変換機能を組み込む | [Rust](rust.md) |
| プルリクエストで変更された文書をプレビューする | [CI と GitHub Actions](ci.md) |
| 写真、スキャン画像、AI が生成した画像を滑らかな輪郭線にする | [画像を SVG に](images.md) |
| 文書や図を、AI モデルが読んで真似できるテキストとして渡す | [AI プロンプト向けの SVG](ai.md) |
| 実際のアプリにアップロードのプレビュー、ジョブキュー、ドキュメントのビルドを組み込む | [レシピ](recipes.md) |
| 公開されている実際の資料で、できたこととできなかったことを知る | [実際の資料で試した結果](real-documents.md) |
| PDF、Word、Excel、PowerPoint のファイルがどう表示されるかを知る | [PDF と Office 文書](office.md) |
| draw.io、BPMN、Mermaid の図を公開し、編集できる状態を保つ | [ダイアグラム](diagrams.md) |
| DXF の図面、STEP の部品、IFC の建物、基板を CAD ソフトなしで表示する | [CAD、PCB、3D](cad.md) |
| 人が確認すべきページをコードで判断する | [変換レポートの読み方](reports.md) |
| 読み込み処理を直す、新しいフォーマットを追加する | [document-svg の内部](internals.md) |

## どのパッケージが必要か {#packages}

どのパッケージにも、Rust で書かれた同じ変換器が入っています。違うのは呼び出す場所だけです。

| パッケージ | インストール | 呼び出す場所 |
|---|---|---|
| `docsvg` コマンド | `cargo install document-svg --locked`、または GitHub Releases のビルド済みファイル | ターミナル、シェルスクリプト、CI、AI アシスタント |
| PyPI `document-svg` | `python -m pip install document-svg` | Python 3.10 以降 |
| npm `document-svg` | `npm install document-svg` | Node.js 18 以降、Electron |
| crates.io `document-svg` | `cargo add document-svg` | Rust プログラム |
| ブラウザビューア | リポジトリからビルド | サーバーなしの Web ページ |

## どこで使っても変わらない 3 つのこと {#promises}

- **ファイルは手元のマシンから出ません。** アップロードは一切なく、アカウント、キー、ネットワーク接続も不要です。機密ファイルにも、インターネットにつながっていないマシンでも使えます。
- **ファイルは読むだけで、実行しません。** 文書内のマクロ、スクリプト、外部リンク、リモート画像は実行も取得もしません。
- **描画できなかったものはレポートに残ります。** 変換のたびにレポートを書き出します。近似したものや省いたものがあれば、ページごとにレポートに記録されます。

## 困ったときは {#help}

- ちょっとした疑問: [よくある質問](faq.md)に答えがあるかもしれません。
- 表示がおかしい: ファイル（または同じ問題が起きるもっと小さいファイル）と `conversion.json` レポートを添えて [issue](https://github.com/ryusui-hiro/document-svg/issues) を作成してください。
- セキュリティ上の問題: 公開の issue は作らず、[SECURITY.md](https://github.com/ryusui-hiro/document-svg/blob/main/SECURITY.md) の手順に従ってください。
- 各リリースと変更内容: [CHANGELOG.md](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md)
