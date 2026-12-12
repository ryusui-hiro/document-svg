# 注釈セッション

`docsvg session` は、アプリや MCP ホストが文書ビューアのまわりで持つ状態（表示中のページ、選択、モデルの提案、人の判断、まだ保存していない変更）を、型の決まったコマンドだけが変える JSON として保ちます。

レビューアプリ、デスクトップツール、エージェントのホストにビューアを組み込むときに使います。承認がまだ有効か、レイアウトが変わったあと人にもう一度聞くべきものは何か、いまセッションを閉じたら何が失われるかに、どのランタイムでも同じ答えが返ります。[アンカーと注釈](annotations.md)の上に作られていて、それ自体は変えません。

## 始める前に {#before}

- 2.3.0 より新しい `docsvg` が `PATH` にあること。[インストール](installation.md#cli)を見てください。
- `docsvg manifest` で記述した文書（[文書を記述する](annotations.md#manifest)）か、`indexDocument` が返す JSON。
- 認証はホストの役目です。セッションが持つのはホストが与えた権限だけで、資格情報は持ちません。

## セッションを開く {#open}

```bash
docsvg manifest drawing.pdf --output anchors/drawing --document-id drawing
docsvg session open --manifest anchors/drawing/manifest.json \
  --session-id s-1 --level review --allow-output annotations \
  --annotations notes.json --expires-at 2026-12-12T18:00:00Z --output s-1.json
docsvg session replay s-1.json commands.json \
  --manifest anchors/drawing/manifest.json --output s-1.json
```

`s-1.json` がセッションです。アプリが状態を置く場所に保存してください。`replay` はコマンドの JSON 配列を順に適用し、コマンドごとに結果を 1 つ出力します。`apply` は 1 つだけ受け取ります。拒否されたコマンドがあると終了コードは 1 になりますが、適用できたコマンドまでのセッションは書き出されます。

```json
{
  "schemaVersion": "1.0", "requestId": "r-3", "sessionId": "s-1", "documentId": "drawing",
  "type": "approve", "annotationId": "valve-note",
  "expectedRevision": 1, "expectedDisplayRevision": "sha256:ddfc1a04…",
  "actor": { "id": "k.sato", "kind": "person" }, "at": "2026-12-12T10:02:00Z"
}
```

## コマンドと結果 {#commands}

| コマンド | すること | 返るイベント |
|---|---|---|
| `read` | 現在の状態。セッションが閉じたあとも使える | `sessionRead` |
| `view` | 表示中のページ、CSS の大きさ、デバイスピクセル比、回転 | `viewChanged` |
| `select` | セレクタ、またはビュー上で描いた `region`。ページポイントで保存する | `selectionChanged` |
| `propose` | 未判断の提案。人が作ったものや判断したものは上書きしない | `proposalChanged` |
| `edit` | 注釈の追加、変更、`remove` | `proposalChanged` |
| `approve`、`reject` | 人の判断と、判断したときの根拠 | `decisionMade` |
| `save`、`confirmSave` | ホストに保存を頼み、ホストが保存したリビジョンを伝える | `saveRequested`、`saved` |
| `export` | 許可されていれば `annotations`、`decisions`、`jsonl`、`w3c`、`coco`、`yolo` | `exported` |
| `renew`、`sourceRevised`、`end`、`expire` | ホストが管理するライフサイクル | `permissionsChanged`、`sourceRevised`、`sessionEnded`、`sessionExpired` |

結果は `applied`、`duplicate`、またはコード付きの `rejected` のどれかです。拒否されたコマンドは何も変えず、`commandRejected` イベントが返ります。

| コード | 意味 |
|---|---|
| `stale_revision` | `expectedRevision` が今の注釈リビジョンと違う。別の人かホストが先に変えた。読み直してから判断し直す。 |
| `display_mismatch` | コマンドが別のレイアウトで作られた、または渡した文書が別のレイアウト。 |
| `revision_required` | `expectedRevision` か `expectedDisplayRevision` のない変更。 |
| `request_conflict` | 別のコマンドにすでに使ったリクエスト ID。同じコマンドの再送は `duplicate` になり、最初のイベントが返る。 |
| `session_mismatch`、`document_mismatch` | 別のセッションか文書あて。セッションが作り直された場合はメッセージに出る。 |
| `permission_denied`、`page_out_of_range`、`output_not_allowed` | 許可されていない。 |
| `session_closed`、`session_expired` | 終了、置き換え、または `expiresAt` を過ぎた。 |
| `target_unresolved`、`document_required`、`not_found`、`invalid_annotation`、`invalid_command`、`unsupported_version` | 確かめられない、または形が正しくない。 |

JSON Schema は `schemas/1.0/session.schema.json`、`command.schema.json`、`event.schema.json` です。`docsvg session validate file.json` でどれも確かめられます。

## ソース、表示、注釈のリビジョン {#identities}

```bash
docsvg session identity --manifest anchors/drawing/manifest.json
```

| 識別 | フィールド | 変わるとき |
|---|---|---|
| ソース | `sourceSha256` | バイト列が変わったとき。 |
| 表示 | `displayRevision` | レイアウトが変わったとき。ページの大きさ、ページのテキスト、要素の ID・枠・テキスト・表示状態のどれか。 |
| 注釈 | `annotations.revision` | 注釈の集合が変わったとき。 |

表示リビジョンには変換器のバージョンとオプションを含めません。新しい docsvg が同じレイアウトを描けば同じ表示で、同じバージョンでも表の行が動けば別の表示です。ズーム、デバイスピクセル比、ページの回転はビューの状態で、どれで描いた範囲もページポイントで保存され、同じ要素を選びます。

## 権限 {#permissions}

| `--level` | 許すこと |
|---|---|
| `read-only` | `read`、`view`、`export` |
| `select-only` | 加えて `select` |
| `review` | 加えて `propose`、`approve`、`reject`、`save`、`confirmSave` |
| `edit` | 加えて `edit` |

`--page` で使えるページを絞り（既定は全ページ）、`--allow-output` で `export` が書き出せるものを並べます。許可しないものは書き出しません。動いているセッションの権限は `renew` で狭めることしかできず、広げるには新しいセッションを作ります。

## レイアウトが変わったら {#layouts}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg session reopen s-1.json --manifest anchors/v2/manifest.json \
  --session-id s-2 --level review --output s-2.json
```

```text
s-2 on another display; 3 decision(s) kept, 0 in force
specify again on this display: p-110-rect, p-110-cell, p-85
```

`reopen` は再読み込みや再変換のあとに、文書の上でセッションを作り直します。同じ表示なら判断は有効なままで、未保存の変更も引き継ぎます。別の表示ではどの判断も有効になりません。判断はどこで何を承認したかの記録としてすべて残り、判断済みの注釈は `needs_review` に戻り、`respecify` に元の根拠テキストと、セレクタが今どこを指すかを並べて人の確認を待ちます。古い表示で保存していなかった変更は適用せず `recovered` に残します。最初の表示で作り直せば、その判断がそのまま戻ります。

`tests/fixtures/sdk-session` のフィクスチャがその理由を示しています。レイアウト B では表の行が動いたため、「Inlet pressure 110 kPa」の上で承認した矩形はページ上にあっても何も覆っていません。

## 保存と終了 {#save}

`save` には `saveRequested` が返ります。注釈の集合と、`baseRevision` 以降に保存していないものです。保存済みのリビジョンがまだ `baseRevision` のときだけ一度に保存し、保存したリビジョンを `confirmSave` で送ってください。`end`、期限切れ、`sourceRevised` には、まだ保存していないもの（変更前後の注釈と各判断）が返り、人のしたことが黙って失われることはありません。

## コードとエージェントから {#api}

```js
const { indexDocument, openSession, applySessionCommand, reopenSession } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
let session = openSession(document, { sessionId: 's-1', permissions: { level: 'review', outputs: ['annotations'] } })
const { session: next, outcome } = applySessionCommand(session, command, document)
```

- **Rust:** `document_svg::sdk::session::DocumentSession`（`open`、`apply`、`reopen`、`unsaved`）、`reduce`、`replay`。
- **Node.js:** `sessionIdentity`、`openSession`、`applySessionCommand`、`replaySession`、`reopenSession`、`validateSession`。
- **WebAssembly:** 同じものをスネークケースで。`index_document` のあとに使います。
- **MCP:** `read_session` と `validate_session` がセッションを読んで確かめ、コピーの上でコマンドを試します。何も書きません。
- **Python:** 公開していません。`docsvg session` を使ってください。

## MCP Apps、ネイティブビルド、ネットワークがないとき {#fallbacks}

- **MCP Apps に対応していない MCP ホスト:** セッションのツールはテキストと JSON で答えます。セッションはホストが持ち、上のランタイムのどれかでコマンドを適用します。
- **ネイティブビルドがない:** WebAssembly ビルドがページの中で同じ reducer を動かします。文書はバイト列から索引します。
- **ネットワークがない:** セッションに必要なものはありません。時刻は時計ではなくコマンドから取ります。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **rendition ID が変わってもレイアウトが変わったとは限らず、同じでも同じレイアウトとは限りません。** `displayRevision` を比べてください。

> [!WARNING]
> **まだ解決できる矩形が別のものを覆っていることがあります。** レイアウトが変わったら `respecify` の各項目を人に確かめ、`check` を注釈に写さないでください。

> [!WARNING]
> **reducer が返したセッションを保ってください。** 古いコピーへのコマンドは古いとして拒否されるか重複として扱われ、混ぜ合わされることはありません。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md)：セレクタ、サイドカー、再アンカー。
- [コマンドライン](cli.md)：`docsvg` のすべてのサブコマンド。
- [Node.js](node.md)：これらの関数を含むパッケージ。
- [AI プロンプト向けの SVG](ai.md)：MCP サーバーとそのツール。
