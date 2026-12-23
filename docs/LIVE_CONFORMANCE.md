# Trying the GPT-6.3 Astra flows on the real API

docsvg never calls a model and holds no key. The flows it offers to apps that do were written from OpenAI's published documentation. `scripts/live-conformance/live.py` runs them on the real Responses API with your own key, and keeps what the API answered so that CI can replay it without one ([#501](https://github.com/ryusui-hiro/document-svg/issues/501)).

**State on 2026-12-23: no flow has been run on the real API.** The recordings in `tests/fixtures/live/documented` were written by hand from the documentation. They show that docsvg reads the documented items, not that the API sends them. `live.py status` lists which flows have a real recording.

## Run it

You need Python 3, a built `docsvg`, `ffmpeg` (for the `inspection` flow) and an API key in `OPENAI_API_KEY`. The key is read from the environment only.

```bash
cargo build --bin docsvg
python3 scripts/live-conformance/live.py run --yes --docsvg target/debug/docsvg
```

This costs money. Without `--yes` nothing is sent. Name flows to run only those, for example `run --yes motion strict`.

| Limit | Default | For |
|---|---|---|
| `--max-requests` | 80 | all flows together |
| `--max-usd` | 5 | all flows together, by the kit's estimate |
| `--max-seconds` | 900 | each flow; a background response is cancelled |

The limits are checked before each request, so the last one can go over. The estimate uses the prices in `api.py` (2026-12-23) and does not tell cache writes apart; the bill is OpenAI's.

## The flows

All inputs are the repository's fixtures or drawn by the kit. No customer document, recording or voice is sent.

| Flow | What it tries | What counts as right |
|---|---|---|
| `tools` | Function tools through `docsvg mcp --transport responses`, with a picture in the output | The words on a slide, and the shape and colour only the picture shows |
| `motion` | `video_read` executed by docsvg | Two moments of a logo's motion within 0.15 s, accepted by `docsvg motion findings` |
| `deck` | One page of `docsvg compose deck`, sent back until it passes | The page passes, with no number of the model's own |
| `remarks` | Remarks from a made-up meeting, spoken in captions, for `docsvg annotate import-remarks` | Each remark's second and page |
| `inspection` | An MP4 read on OpenAI's side, for `docsvg binding import-video` | Four readings, each while in view |
| `answers` | Grounded answers for `docsvg annotate verify-answer` | The values, and whether the checker's verdict agrees with labels written beforehand |
| `goal` | `docsvg goal score` called in Persistent mode, in the background | The statuses reported as scored |
| `strict` | The output schemas with `"strict": true` | The API takes them |

Requests use `store: false`. The `inspection` video is uploaded with an expiry of one hour and deleted at the end.

They do not try sound, telling speakers apart, real screen shares or gauges, the Secure MCP Tunnel, or a run of many hours.

## What it leaves

In `tests/fixtures/live/recorded`:

- one recording per flow that finished. Ids are replaced by numbers, pictures and video by their type, size and hash, times by zero, and encrypted reasoning, accounts and keys are removed. The kit refuses to write a recording in which it still finds one of these.
- `measurement.json`: for each flow the tokens, estimated cost, seconds, what was right, how far the seconds were off, the reads and frame rates the model asked for, and which schemas were accepted as strict.

Read the recordings before you commit them. Then replace the matching lines of the guides' "What is not verified" sections with the date, the model and the result.

## Replay

```bash
python3 scripts/live-conformance/live.py replay --docsvg target/debug/docsvg
```

`cargo test` runs this (`tests/live_conformance.rs`). The answers come from the recordings; the bridge, the importers and the checkers run for real. A recording fails when

- an adapter cannot read it, or the score differs from the recorded one;
- an answer has a field, a type or an item that `shapes.json` does not know, or lacks one it requires: the message names the field;
- today's kit would send a request with other fields than the recorded one;
- it holds something that looks like a key, an id or a person's folder.

When the API changes, or on the first real recording, look at the differences and make sure the adapters read them, then accept them:

```bash
python3 scripts/live-conformance/live.py shapes
python3 scripts/live-conformance/live.py shapes --accept
```

After changing what a flow sends, `replay --update-requests` rewrites the requests of the documented recordings. A real recording has to be made again.

## Strict schemas

The function tools have optional arguments, so none meets the documented rules of strict mode, and the bridge keeps `"strict": false`. The four output schemas (motion findings, meeting remarks, inspection readings, grounded answers) follow the rules; the `strict` flow asks whether the API agrees. The visual spec does not follow them, as [approval decks](guide/en/approval-decks.md#unverified) explains.
