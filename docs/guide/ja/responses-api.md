# OpenAI Responses API から docsvg のツールを使う

`docsvg mcp --transport responses` は、OpenAI Responses API を呼ぶアプリ向けに docsvg のツールを関数ツールにし、呼び出しを手元で実行して結果だけを返します。`--transport http` は同じツールを `127.0.0.1` の Streamable HTTP で提供します。

Responses API で作るアプリ（たとえば GPT-6.3 Astra を使うもの）はリモートの MCP サーバーを呼べますが、手元で起動したサーバーは呼べません。関数ツールの橋渡しならトンネルは要りません。アプリが橋渡しからツール定義を受け取ってリクエストに入れ、応答の `function_call` 項目を橋渡しに渡します。`docsvg mcp` を自分で起動するエージェントには何も変わりません。標準入出力が既定のままです。

## 始める前に {#before}

- `docsvg` が `PATH` にあること。[インストール](installation.md#cli)を見てください。
- Responses API を呼ぶ自分のアプリと、自分の API キー。docsvg は API を呼ばず、キーを持たず、自分からはどこにも何も送りません。
- サーバーが使えるフォルダーにある文書。起動したフォルダーか `--root` で渡したフォルダー、そして[ライブラリ](library.md)です。

## ツールを関数ツールとして実行する {#bridge}

橋渡しをアプリの子プロセスとして起動し、1 行に 1 リクエストの JSON Lines でやり取りします。

```python
import json, subprocess, sys
from openai import OpenAI

bridge = subprocess.Popen(["docsvg", "mcp", "--transport", "responses", "--root", "docs"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

def ask(request):
    bridge.stdin.write(json.dumps(request) + "\n")
    bridge.stdin.flush()
    return json.loads(bridge.stdout.readline())

client = OpenAI()
tools = ask({"op": "tools"})["tools"]
conversation = [{"role": "user", "content": "docs/q3.pptx で地域別の売上を示しているのはどのスライド？"}]
while True:
    response = client.responses.create(model="gpt-6.3-astra", tools=tools, input=conversation)
    output = [item.model_dump() for item in response.output]
    conversation += output
    if not any(item["type"] == "function_call" for item in output):
        break
    answer = ask({"op": "call", "items": output})
    for line in answer["report"]:
        print(line["name"], line["status"], line["estimated_tokens"], "tokens", file=sys.stderr)
    conversation += answer["input"]
print(response.output_text)
```

| リクエスト | 応答 |
|---|---|
| `{"op": "tools"}` | `{"tools": [...]}`。提供するツールごとに `{"type": "function", "name", "description", "parameters", "strict": false}` |
| `{"op": "call", "items": [...]}` | `{"input": [...], "report": [...], "ignored": [...]}`。次のリクエストに入れる `function_call_output` 項目、それぞれが送る量、docsvg のものではない関数の call id（アプリが自分で答えます） |
| `{"op": "call", "response": {...}}` | 同じ。Responses の応答全体の `output` を読みます |

リクエストに `id` があれば、応答にも同じ `id` が付きます。`report` はアプリとログのためのものです。モデルには送らないでください。

## 手元から出ていくもの {#sent}

ツールは手元で動きます。OpenAI に届くのは、アプリが次のリクエストに入れたものです。橋渡しの既定値は、先に量が見えるように決めてあります。

| 対象 | 既定 | 変えるには |
|---|---|---|
| 提供するツール | 読み取り専用のものだけ（`read_pages`、`check_svg`、`render_svg`、`library_search` など読み取り専用と印の付いたもの） | 書き込むツールは `--allow-tool NAME` |
| 結果の文字 | 送ります。`read_pages` はモデルが別の `max_tokens` を求めない限り推定 20,000 トークンで止まります | `--max-output-tokens N`（既定 100,000）。超えた出力は量を減らすよう求める注記に置き換えます |
| 画像（`render_svg`、`play_media` のフレーム） | 手元に残します。モデルには種類と大きさを書いた 1 行が届きます | `--send-images` で `input_image` として送ります |
| 音声（`read_motion_video` の WAV） | 手元に残します | `--send-audio` で WAV を送ります。`video_read_call_output` では `output.audio`、関数の出力では `input_audio` に入ります |
| 出力ごとの量 | `report` に `estimated_tokens`（文字数 / 3）、`characters`、`pages`、`images_sent`、`image_bytes_sent`、`audio_sent`、`audio_bytes_sent`、`kept_back`、`kept_back_bytes` | |

既定値は、GPT-6.3 Astra のリクエストが割増料金になる入力 272K トークンを大きく下回ります。ただし数えられるのは会話全体です。合計に気を付けてください。

## 2 回送られた呼び出し {#call-log}

`--call-log calls.jsonl` は、すべての呼び出し（call id、ツール、引数の SHA-256、出力とその report）を JSON Lines のファイルに書き、出力を返す前にディスクへ確定させます。ログにある `call_id` は、この実行のものでも前の実行のものでも、ログから答え、ツールをもう一度は実行しません。同じ `call_id` で引数が違うものは拒否します。ログがなければ、同じことを 1 回の実行の間だけ行います。

```bash
docsvg mcp --transport responses --allow-tool convert_document --call-log calls.jsonl
```

書き込むツールには `--call-log` が要ります。ないと橋渡しは起動しません。タイムアウトのあとや Persistent mode でアプリがリクエストを送り直しても、変換や書き込みが 2 回起きないようにするためです。

## MCP を HTTP で提供する {#http}

```bash
export DOCSVG_MCP_TOKEN="$(openssl rand -hex 32)"
docsvg mcp --transport http --read-only --root docs
```

```text
docsvg mcp: Streamable HTTP at http://127.0.0.1:8765/mcp
```

サーバーは `POST /mcp` に `application/json` で答え、`initialize` でセッションを開き（`Mcp-Session-Id`）、`DELETE` で閉じます。自分からストリームを始めることはないので、`GET` には 405 を返します。ツール、フォルダー、ライブラリは標準入出力の `docsvg mcp` と同じで、答えも同じです。

| 守り | 既定 | オプション |
|---|---|---|
| アドレス | `127.0.0.1:8765`。ループバック以外のアドレスは拒否します | `--listen ADDR`、`--allow-non-loopback` |
| ベアラートークン | すべてのリクエストに必須。ないか違えば 401 | `DOCSVG_MCP_TOKEN` か `--token-file FILE`。どちらもなければ新しいトークンを標準エラーに表示します |
| Origin | ループバックの origin だけ。ほかは 403 | `--allow-origin ORIGIN` |
| Host | ループバックに bind している間は、このコンピューターを指す名前に限ります（DNS リバインディング対策） | |
| 本文 | 16 MiB。超えると 413、chunked の本文は 501 | `--max-body BYTES` |
| 接続 | 同時に 4 本。超えると 503。リクエストは 30 秒以内に届く必要があります | `--max-connections N` |
| ツールの呼び出し | 標準入出力と同じく 1 つずつ | |

Responses API から使うには、`127.0.0.1:8765` へ転送するトンネル（OpenAI はそのための Secure MCP Tunnel を案内しています）を動かし、ツールにトークンを渡します。

```json
{
  "type": "mcp",
  "server_label": "docsvg",
  "server_url": "https://YOUR-TUNNEL/mcp",
  "headers": {"Authorization": "Bearer YOUR-TOKEN"},
  "allowed_tools": ["read_pages", "library_search", "check_svg", "render_svg"],
  "require_approval": "never"
}
```

`allowed_tools` は読み取り専用のツールにとどめてください。`convert_document` や `compose_visual` のような書き込むツールを提供するなら、`--read-only` を付けずに（または `--allow-tool NAME` を付けて）起動し、そのツールの `require_approval` を `"always"` にしてください。Persistent mode ではリクエストのたびにトークンを送り直してください。タスクが長く続いても、トークンの寿命は延びません。

`--report-size` は、すべてのツール結果に `_meta["docsvg/sent"]`（文字数、推定トークン数、ページ、画像と音声とそのバイト数）を付けます。HTTP でも標準入出力でも同じです。

## 提供するツールを選ぶ {#tools}

| オプション | 標準入出力、HTTP | Responses の橋渡し |
|---|---|---|
| なし | すべてのツール | 読み取り専用のツール |
| `--read-only` | 読み取り専用のツール | 読み取り専用のツール |
| `--allow-tool NAME` | `--read-only` と併せると NAME も | NAME も。書き込む NAME には `--call-log` が必要 |

提供していないツールは一覧に載らず、それでも呼ばれたら `--allow-tool` を示すエラーで答えます。フォルダーの外のパス、`..` やシンボリックリンクでフォルダーの外に出るパスは、どの経路でも拒否します。

## 確かめていないこと {#unverified}

以下は公開されている説明から書き、API キーもネットワークも使わずに、記録した会話と手元の HTTP クライアントで確かめました。自分のキーで実 API を試すキットがリポジトリにあります（[実行方法](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)）。キーを使った実行の記録はまだありません。

- Responses API が MCP ツールの結果の画像（`render_svg`）をモデルに渡すのか、文字だけなのか。
- Secure MCP Tunnel の提供状況、料金、データ保持、送ってくる `Host` と `Origin`。
- Agents API が同じ関数ツール定義を受け付けるか、関数ツールの数と大きさの上限。
- `function_call_output` の `input_image`（`--send-images`）は API リファレンスから書いたもので、API には送っていません。
- `function_call_output` の `input_audio`（`--send-audio`）。API リファレンスに載っているのは文字・画像・ファイルで、音声はありません。
- 動画の項目を、API が公式ガイドのとおりの形で送り、受け取るか。[SVG のモーションを動画としてモデルに見せる](video-read.md#unverified)を見てください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **アプリが送ったものは手元から出ていきます。** 橋渡しと HTTP サーバーはファイルを手元に残しますが、リクエストに入れた出力はすべて OpenAI に届きます。大きな結果を送る前に `report` を読み、質問に要らない限り画像は手元に残してください。

> [!WARNING]
> **トークンをコマンドラインで渡さないでください。** プロセスの引数は同じコンピューターのほかの利用者にも読めます。`DOCSVG_MCP_TOKEN` か、自分だけが読める `--token-file` を使い、漏れたかもしれないときは新しいトークンを作ってください。

> [!WARNING]
> **`--allow-non-loopback` はポートをネットワークに開きます。** トークンは必要なままですが、サーバーは平文の HTTP を話します。前に TLS を置くか、TLS を持つトンネルを使ってください。

> [!WARNING]
> **1 つの呼び出しログには橋渡しを 1 つだけ。** 2 つの橋渡しが 1 つのログに書くと互いの呼び出しが見えないので、もう一方に送り直された呼び出しは再び実行されます。

## 関連ページ {#related}

- [AI プロンプト向けの SVG](ai.md#assistants): すべてのツールと、エージェントがそれで何をするか。
- [インストール](installation.md#mcp): Claude Code、Codex、GitHub Copilot を標準入出力でつなぐ方法。
- [変換結果を保存して参照する](library.md): ツールが使うライブラリ。
- [コマンドライン](cli.md#ai): `prompt`、`check`、`mcp`。
- [SVG のモーションを動画としてモデルに見せる](video-read.md#bridge): `{"op": "video"}` と `video_read_call` 項目。
