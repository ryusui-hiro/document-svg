# レシピ

ここにあるレシピは、それぞれ 1 つの実際のアプリケーションへの組み込みを最初から最後まで示したものです。コピーしてそのまま動かせるコード、期待される出力、避けるべき間違いをまとめています。API の説明は [Python](python.md) と [Node.js](node.md) のガイドにあります。これらのページでは、その API を Web フレームワーク、コンテナ、サーバーレス関数、ジョブキュー、サイトのビルド、文書の一覧で実際に使います。

どのサンプルも、公開されているパッケージ（`pip install document-svg`、`npm install document-svg`、バージョン 2.1.0）で実行しました。ここで実行できなかった手順については、レシピの中でそう書いています。

:::cards
- [FastAPI のアップロード API](recipe-fastapi.md): 文書をアップロードすると、そのページが SVG で返ります。サイズの上限、固定サイズのスレッドプール、HTTP ステータスコードとしてのエラーを含みます。
- [Flask のアップロード API](recipe-flask.md): 同じ API を数行の Flask で書きます。既存の WSGI アプリ向けです。
- [Next.js と Express のルート](recipe-node-server.md): Node.js バインディングの非同期の `preview()` を使う、Next.js のルートハンドラーと Express のルートです。
- [Docker イメージ](recipe-docker.md): 公開されている wheel または npm パッケージから作る、x86-64 と Arm 向けの小さなサービスイメージです。
- [サーバーレス関数](recipe-serverless.md): S3 へのアップロードで起動する AWS Lambda 関数です。コールドスタートと `/tmp` を説明し、Cloud Run についての注意も載せています。
- [バックグラウンドのジョブキュー](recipe-queue.md): 大きな PDF を RQ または BullMQ のワーカーで変換し、レポートの `version` でキャッシュし、ページを S3 に保存します。
- [静的サイトのダイアグラム](recipe-static-site.md): MkDocs、Docusaurus、Hugo がサイトをビルドするときに、`.drawio` と `.bpmn` のファイルを SVG として描画します。
- [文書一覧のサムネイル](recipe-thumbnails.md): 読み込む前からサイズがわかる、最初のページのサムネイルです。
:::

## レシピの選び方 {#choosing}

| 手元にあるもの | 最初に読むレシピ |
|---|---|
| ファイルをアップロードするとすぐに表示される Web アプリ | [FastAPI](recipe-fastapi.md)、[Flask](recipe-flask.md)、[Next.js と Express](recipe-node-server.md) |
| 数百ページのファイル、または一度に大量のファイル | [バックグラウンドのジョブキュー](recipe-queue.md) |
| オブジェクトストレージに届くアップロード | [サーバーレス関数](recipe-serverless.md) |
| コンテナとしてデプロイするサービス | [Docker イメージ](recipe-docker.md)、続けて Web 向けのレシピのどれか |
| Markdown と並べて管理しているダイアグラム | [静的サイトのダイアグラム](recipe-static-site.md) |
| 文書の一覧やグリッド | [文書一覧のサムネイル](recipe-thumbnails.md) |

## どのレシピにも共通すること {#common}

- **他人から届くファイルには上限を設ける。** どのレシピも、`max_input_bytes`（`maxInputBytes`）、`max_pages`、`max_total_svg_bytes` をデフォルトより下げています。デフォルトは信頼できるファイル向けの大きさです。
- **同時に実行する変換の数を限る。** Python では変換中に GIL を解放するので、固定サイズのスレッドプールで、サーバーをふさがずに複数の変換を同時に実行できます。Node.js では libuv のスレッドプールで動くので、イベントループは空いたままです。
- **エラーは文言ではなく種類で分ける。** 上限超過、未対応のフォーマット、壊れたファイルは、それぞれ別の HTTP ステータスやジョブの結果に対応させます。レシピでは、[エラーの表](python.md#errors)にあるとおり、メッセージの先頭（`safety limit exceeded`、`unsupported input`、`invalid input`）か、Python の例外の型を調べます。
- **ページは画像として表示する。** SVG は Blob URL か専用の URL を通して `<img>` に入れ、`innerHTML` には決して入れません。[Web ページにページを表示する](web.md#safety)を参照してください。
- **警告を利用者に見せる。** `needs_review`（`needsReview`）とページごとの `warnings` をページと一緒に渡すので、読む人はどのページが近似なのかがわかります。
