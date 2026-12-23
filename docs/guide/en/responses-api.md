# The docsvg tools from the OpenAI Responses API

`docsvg mcp --transport responses` turns the docsvg tools into function tools for an app that calls the OpenAI Responses API, runs each call on your computer and hands back only the result; `--transport http` serves the same tools over Streamable HTTP on `127.0.0.1`.

Apps built on the Responses API (for example with GPT-6.3 Astra) can call remote MCP servers, but not a server started on your computer. The function-tool bridge needs no tunnel: your app asks the bridge for the tool definitions, sends them with its request, and passes the `function_call` items of the answer back to the bridge. Nothing changes for agents that start `docsvg mcp` themselves: standard input and output stays the default.

## Before you begin {#before}

- `docsvg` on your `PATH`. See [Installation](installation.md#cli).
- Your own app that calls the Responses API, with your own API key. docsvg never calls the API, holds no key and sends nothing anywhere by itself.
- The documents in a folder the server may use: the folder it starts in, or the folders given with `--root`, and the [library](library.md).

## Run the tools as function tools {#bridge}

Start the bridge as a child process of your app and talk to it in JSON Lines, one request per line:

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
conversation = [{"role": "user", "content": "Which slide in docs/q3.pptx shows revenue by region?"}]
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

| Request | Answer |
|---|---|
| `{"op": "tools"}` | `{"tools": [...]}`: one `{"type": "function", "name", "description", "parameters", "strict": false}` per tool offered |
| `{"op": "call", "items": [...]}` | `{"input": [...], "report": [...], "ignored": [...]}`: the `function_call_output` items for your next request, what each would send, and the call ids of functions that are not docsvg's, which your app answers itself |
| `{"op": "call", "response": {...}}` | The same, reading the `output` of a whole Responses answer |

A request may carry an `id`; the answer repeats it. The `report` is for your app and your logs: do not send it to the model.

## What leaves your computer {#sent}

The tools run here. What reaches OpenAI is what your app puts in its next request, and the bridge decides its defaults so that you see the size first:

| What | By default | To change it |
|---|---|---|
| Tools offered | Only the read-only ones (`read_pages`, `check_svg`, `render_svg`, `library_search`, and the others marked read-only) | `--allow-tool NAME` for a tool that writes |
| Text of a result | Sent; `read_pages` stops at 20,000 estimated tokens unless the model asks for another `max_tokens` | `--max-output-tokens N` (default 100,000) replaces a larger output with a note asking for less |
| Pictures (`render_svg`, `play_media` frames) | Kept back; the model reads a line naming the type and size | `--send-images` sends them as `input_image` parts |
| Sound (`read_motion_video`'s WAV) | Kept back | `--send-audio` sends a WAV: as `output.audio` of a `video_read_call_output`, as an `input_audio` part of a function's output |
| Size of each output | In `report`: `estimated_tokens` (characters / 3), `characters`, `pages`, `images_sent`, `image_bytes_sent`, `audio_sent`, `audio_bytes_sent`, `kept_back`, `kept_back_bytes` | |

The default stays well under the 272K input tokens above which a GPT-6.3 Astra request is charged at a higher rate, but the whole conversation counts: keep an eye on the sum.

## Calls sent twice {#call-log}

`--call-log calls.jsonl` writes every call to a JSON Lines file (call id, tool, a SHA-256 of the arguments, the output and its report) and makes it durable before the output is returned. A `call_id` already in the log, from this run or an earlier one, is answered from the log and not run again; the same `call_id` with other arguments is refused. Without a log the same holds for one run only.

```bash
docsvg mcp --transport responses --allow-tool convert_document --call-log calls.jsonl
```

A writing tool needs `--call-log`: the bridge refuses to start without one, so a request your app resends after a timeout or with Persistent mode does not convert or write twice.

## Serve MCP over HTTP {#http}

```bash
export DOCSVG_MCP_TOKEN="$(openssl rand -hex 32)"
docsvg mcp --transport http --read-only --root docs
```

```text
docsvg mcp: Streamable HTTP at http://127.0.0.1:8765/mcp
```

The server answers `POST /mcp` with `application/json`, opens a session on `initialize` (`Mcp-Session-Id`), ends it on `DELETE` and answers `GET` with 405, since it never starts a stream of its own. The tools, folders and library are those of `docsvg mcp` over standard input and output, and the answers are the same.

| Guard | Default | Option |
|---|---|---|
| Address | `127.0.0.1:8765`; an address other than loopback is refused | `--listen ADDR`, `--allow-non-loopback` |
| Bearer token | Required on every request; 401 without it or with another | `DOCSVG_MCP_TOKEN` or `--token-file FILE`; without either a new token is printed on standard error |
| Origin | Only loopback origins; others get 403 | `--allow-origin ORIGIN` |
| Host | Must name this computer while bound to loopback (against DNS rebinding) | |
| Body | 16 MiB; 413 above, and chunked bodies get 501 | `--max-body BYTES` |
| Connections | 4 at once; more get 503; a request must arrive within 30 seconds | `--max-connections N` |
| Tool calls | One at a time, as over standard input and output | |

To reach it from the Responses API, run a tunnel that forwards to `127.0.0.1:8765` (OpenAI documents a Secure MCP Tunnel for this) and give the tool the token:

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

Keep `allowed_tools` to read-only tools. If you offer a writing tool such as `convert_document` or `compose_visual`, start the server without `--read-only` (or with `--allow-tool NAME`) and set `require_approval` to `"always"` for it. With Persistent mode, send the token again with every request: a longer-running task does not make a token live longer.

`--report-size` adds `_meta["docsvg/sent"]` to every tool result (characters, estimated tokens, pages, pictures and sound with their bytes), over HTTP and standard input and output alike.

## Which tools to offer {#tools}

| Option | Standard input and output, HTTP | Responses bridge |
|---|---|---|
| none | Every tool | Read-only tools |
| `--read-only` | Read-only tools | Read-only tools |
| `--allow-tool NAME` | With `--read-only`, also NAME | Also NAME; a writing NAME needs `--call-log` |

A tool that is not offered is not listed and, if called anyway, answered with an error that names `--allow-tool`. A path outside the folders, a `..` out of them and a symbolic link out of them are refused on every transport.

## What is not verified {#unverified}

These were written from the published descriptions and checked with a recorded conversation and a local HTTP client, without an API key or a network. The repository has a kit that tries them on the real API with your own key ([how to run it](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)); no run with a key has been recorded yet:

- Whether the Responses API passes the pictures of an MCP tool result (`render_svg`) to the model, or only text.
- The availability, price and data retention of the Secure MCP Tunnel, and which `Host` and `Origin` it sends.
- Whether the Agents API takes the same function tool definitions, and the limits on the number and size of function tools.
- `input_image` parts in a `function_call_output` (`--send-images`) were written from the API reference, not sent to the API.
- `input_audio` parts in a `function_call_output` (`--send-audio`): the API reference lists text, pictures and files there, not sound.
- That the API sends and takes the video items in the shape its guide shows; see [Show a model SVG motion as video](video-read.md#unverified).

## Pitfalls {#pitfalls}

> [!WARNING]
> **What your app sends leaves your computer.** The bridge and the HTTP server keep the files here, but every output you put in a request goes to OpenAI. Read the `report` before you send a large result, and keep pictures behind unless the question needs them.

> [!WARNING]
> **Never pass the token on the command line.** Other users of the computer can read a process's arguments. Use `DOCSVG_MCP_TOKEN` or a `--token-file` only you can read, and make a new token when one may have leaked.

> [!WARNING]
> **`--allow-non-loopback` opens the port to your network.** The token is still required, but the server speaks plain HTTP: put TLS in front of it, or use a tunnel that brings its own.

> [!WARNING]
> **One bridge per call log.** Two bridges writing one log do not see each other's calls, so a call resent to the other one runs again.

## Related pages {#related}

- [SVG for AI prompts](ai.md#assistants): every tool and what an agent does with it.
- [Installation](installation.md#mcp): connecting Claude Code, Codex and GitHub Copilot over standard input and output.
- [Keep and find converted files](library.md): the library the tools use.
- [Command line](cli.md#ai): `prompt`, `check` and `mcp`.
- [Show a model SVG motion as video](video-read.md#bridge): `{"op": "video"}` and `video_read_call` items.
