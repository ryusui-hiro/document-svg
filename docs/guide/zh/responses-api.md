# 从 OpenAI Responses API 使用 docsvg 的工具

`docsvg mcp --transport responses` 为调用 OpenAI Responses API 的应用把 docsvg 的工具变成函数工具，在你的电脑上执行每次调用，只交回结果；`--transport http` 则在 `127.0.0.1` 上以 Streamable HTTP 提供同样的工具。

基于 Responses API 的应用（例如使用 GPT-6.3 Astra 的应用）可以调用远程 MCP 服务器，但不能调用在你电脑上启动的服务器。函数工具桥接不需要隧道：应用向桥接要来工具定义，随请求发送，再把回答中的 `function_call` 项交给桥接。对自己启动 `docsvg mcp` 的智能体来说什么都没有变：默认仍是标准输入输出。

## 开始之前 {#before}

- `docsvg` 在 `PATH` 中。参见[安装](installation.md#cli)。
- 你自己的、调用 Responses API 的应用，以及你自己的 API 密钥。docsvg 从不调用该 API，不保存密钥，也不会自行向任何地方发送任何内容。
- 文档位于服务器可以使用的文件夹中：启动时所在的文件夹或用 `--root` 指定的文件夹，以及[资料库](library.md)。

## 把工具作为函数工具运行 {#bridge}

把桥接作为应用的子进程启动，用每行一个请求的 JSON Lines 与它通信：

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
conversation = [{"role": "user", "content": "docs/q3.pptx 中哪一页幻灯片展示了各地区的收入？"}]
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

| 请求 | 回答 |
|---|---|
| `{"op": "tools"}` | `{"tools": [...]}`：每个提供的工具一个 `{"type": "function", "name", "description", "parameters", "strict": false}` |
| `{"op": "call", "items": [...]}` | `{"input": [...], "report": [...], "ignored": [...]}`：放进下一次请求的 `function_call_output` 项、每项会发送多少，以及不属于 docsvg 的函数的 call id（由应用自己回答） |
| `{"op": "call", "response": {...}}` | 同上，读取整个 Responses 回答的 `output` |

请求可以带 `id`，回答会带上同一个 `id`。`report` 供应用和日志使用，不要发给模型。

## 哪些内容会离开你的电脑 {#sent}

工具在本机运行。到达 OpenAI 的，是应用放进下一次请求的内容。桥接的默认值让你先看到数量：

| 内容 | 默认 | 如何更改 |
|---|---|---|
| 提供的工具 | 只有只读工具（`read_pages`、`check_svg`、`render_svg`、`library_search` 以及其他标为只读的工具） | 会写入的工具用 `--allow-tool NAME` |
| 结果中的文字 | 发送；除非模型要求其他 `max_tokens`，`read_pages` 在估计 20,000 个 token 处停止 | `--max-output-tokens N`（默认 100,000）：更大的输出会被替换为请求减少内容的说明 |
| 图片（`render_svg`、`play_media` 的帧） | 留在本机；模型读到一行写明类型和大小的说明 | `--send-images` 以 `input_image` 发送 |
| 声音（`read_motion_video` 的 WAV） | 留在本机 | `--send-audio` 发送 WAV：在 `video_read_call_output` 中为 `output.audio`，在函数输出中为 `input_audio` |
| 每个输出的大小 | 在 `report` 中：`estimated_tokens`（字符数 / 3）、`characters`、`pages`、`images_sent`、`image_bytes_sent`、`audio_sent`、`audio_bytes_sent`、`kept_back`、`kept_back_bytes` | |

默认值远低于 GPT-6.3 Astra 请求按更高费率计费的 272K 输入 token，但计算的是整个对话：请留意总量。

## 发送了两次的调用 {#call-log}

`--call-log calls.jsonl` 把每次调用（call id、工具、参数的 SHA-256、输出及其 report）写入 JSON Lines 文件，并在返回输出之前将其持久化。日志中已有的 `call_id`，无论来自本次运行还是之前的运行，都从日志回答，不会再次运行工具；同一 `call_id` 但参数不同的调用会被拒绝。没有日志时，这只在一次运行内成立。

```bash
docsvg mcp --transport responses --allow-tool convert_document --call-log calls.jsonl
```

会写入的工具需要 `--call-log`：没有它桥接不会启动，这样应用在超时后或在 Persistent mode 下重发请求时，转换或写入不会发生两次。

## 通过 HTTP 提供 MCP {#http}

```bash
export DOCSVG_MCP_TOKEN="$(openssl rand -hex 32)"
docsvg mcp --transport http --read-only --root docs
```

```text
docsvg mcp: Streamable HTTP at http://127.0.0.1:8765/mcp
```

服务器以 `application/json` 回答 `POST /mcp`，在 `initialize` 时打开会话（`Mcp-Session-Id`），在 `DELETE` 时结束会话；它从不主动开启流，因此对 `GET` 回答 405。工具、文件夹和资料库与标准输入输出的 `docsvg mcp` 相同，回答也相同。

| 防护 | 默认 | 选项 |
|---|---|---|
| 地址 | `127.0.0.1:8765`；拒绝回环以外的地址 | `--listen ADDR`、`--allow-non-loopback` |
| Bearer 令牌 | 每个请求都必须携带；缺少或不符时返回 401 | `DOCSVG_MCP_TOKEN` 或 `--token-file FILE`；两者都没有时，在标准错误输出上打印一个新令牌 |
| Origin | 只接受回环 origin；其他返回 403 | `--allow-origin ORIGIN` |
| Host | 绑定在回环地址时必须指向本机（防范 DNS 重绑定） | |
| 请求体 | 16 MiB；超过返回 413，chunked 请求体返回 501 | `--max-body BYTES` |
| 连接 | 同时 4 个；更多返回 503；请求必须在 30 秒内到达 | `--max-connections N` |
| 工具调用 | 与标准输入输出一样逐个执行 | |

要从 Responses API 访问，请运行一个转发到 `127.0.0.1:8765` 的隧道（OpenAI 为此介绍了 Secure MCP Tunnel），并把令牌交给工具：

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

`allowed_tools` 请只列只读工具。如果要提供 `convert_document` 或 `compose_visual` 这类会写入的工具，请不带 `--read-only`（或带上 `--allow-tool NAME`）启动服务器，并把该工具的 `require_approval` 设为 `"always"`。在 Persistent mode 下，每次请求都要重新发送令牌：任务运行得更久，并不会让令牌的有效期变长。

`--report-size` 为每个工具结果加上 `_meta["docsvg/sent"]`（字符数、估计 token 数、页数、图片和声音及其字节数），HTTP 与标准输入输出都一样。

## 选择提供哪些工具 {#tools}

| 选项 | 标准输入输出、HTTP | Responses 桥接 |
|---|---|---|
| 无 | 所有工具 | 只读工具 |
| `--read-only` | 只读工具 | 只读工具 |
| `--allow-tool NAME` | 与 `--read-only` 一起使用时也提供 NAME | 也提供 NAME；会写入的 NAME 需要 `--call-log` |

未提供的工具不会出现在列表中，若仍被调用，会以指出 `--allow-tool` 的错误回答。文件夹之外的路径、用 `..` 或符号链接跳出文件夹的路径，在所有方式下都会被拒绝。

## 尚未验证的内容 {#unverified}

以下内容根据公开的说明编写，并在不使用 API 密钥和网络的情况下，用录制的对话和本机 HTTP 客户端做了检查。仓库中有一套工具，可用你自己的密钥在真实 API 上试验（[运行方法](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)）；目前还没有用密钥运行的记录：

- Responses API 是否会把 MCP 工具结果中的图片（`render_svg`）交给模型，还是只交文字。
- Secure MCP Tunnel 的提供情况、价格、数据保留，以及它发送的 `Host` 和 `Origin`。
- Agents API 是否接受相同的函数工具定义，以及函数工具数量和大小的上限。
- `function_call_output` 中的 `input_image`（`--send-images`）是根据 API 参考编写的，没有发送给 API。
- `function_call_output` 中的 `input_audio`（`--send-audio`）：API 参考在此只列出文字、图片和文件，没有声音。
- API 是否按其指南所示的形状发送和接受视频项；参见[把 SVG 动效作为视频给模型看](video-read.md#unverified)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **应用发送的内容会离开你的电脑。** 桥接和 HTTP 服务器让文件留在本机，但你放进请求的每个输出都会发给 OpenAI。发送大的结果之前先看 `report`，除非问题需要，否则让图片留在本机。

> [!WARNING]
> **不要在命令行上传递令牌。** 同一台电脑的其他用户可以读取进程的参数。请使用 `DOCSVG_MCP_TOKEN` 或只有你能读取的 `--token-file`，令牌可能泄露时请生成新的。

> [!WARNING]
> **`--allow-non-loopback` 会把端口开放给你的网络。** 仍然需要令牌，但服务器使用明文 HTTP：请在前面放置 TLS，或使用自带 TLS 的隧道。

> [!WARNING]
> **一个调用日志只配一个桥接。** 两个桥接写同一个日志时看不到彼此的调用，因此重发给另一个桥接的调用会再次运行。

## 相关页面 {#related}

- [用于 AI 提示词的 SVG](ai.md#assistants)：所有工具以及智能体用它们做什么。
- [安装](installation.md#mcp)：通过标准输入输出连接 Claude Code、Codex 和 GitHub Copilot。
- [保存并查找转换结果](library.md)：工具使用的资料库。
- [命令行](cli.md#ai)：`prompt`、`check` 和 `mcp`。
- [把 SVG 动效作为视频给模型看](video-read.md#bridge)：`{"op": "video"}` 和 `video_read_call` 项。
