# Few-shot sample: draw a process diagram in a house style

[日本語](README.ja.md)

SVG is text, so a page that `docsvg` converted can go straight into a prompt.
Show a model two converted diagrams as worked examples and it can draw a new
diagram the same way: same page size, shapes, colours, fonts and arrowheads.

| File | What it is |
|---|---|
| [`examples/order-fulfillment.svg`](examples/order-fulfillment.svg) | Example 1. Converted by `docsvg` from [`../source/sample.bpmn`](../source/sample.bpmn). |
| [`examples/invoice-approval.svg`](examples/invoice-approval.svg) | Example 2. Converted by `docsvg` from [`source/invoice-approval.bpmn`](source/invoice-approval.bpmn). |
| [`prompt.md`](prompt.md) | The whole prompt: instructions, the two examples as user/assistant turns, and the new request. |
| [`response/return-handling.svg`](response/return-handling.svg) | The answer a model wrote for the new request. |

| Example 1 | Example 2 | Model's answer |
|---|---|---|
| <img src="examples/order-fulfillment.svg" alt="Order fulfillment diagram" width="260"> | <img src="examples/invoice-approval.svg" alt="Invoice approval diagram" width="260"> | <img src="response/return-handling.svg" alt="Return handling diagram written by the model" width="260"> |

## How the examples were made

`scripts/make_samples.py` converts each BPMN file with `--no-metadata` and then
shrinks the SVG, which keeps each example around 9 KB (about 3,000 tokens):

```bash
docsvg samples/source/sample.bpmn --output out --no-metadata
docsvg transform out/page-0001.svg --output examples/order-fulfillment.svg \
  --minify --precision 1 --remove-metadata
```

## Where the answer came from

The answer was written by Claude (model `claude-opus-5-5`) in a Claude Code
session, replying to `prompt.md`. It chose the layout and wrote the markup
with a short helper script that repeats the element patterns of the two
examples; one connector that crossed a label was moved by hand afterwards. It
was not converted from a BPMN file. Its hash and this note are recorded in
[`../provenance.json`](../provenance.json).

A model's SVG can be wrong in ways that are hard to see in the markup, so
render it before you use it. The sample script checks this answer the same
way:

```bash
docsvg reverse response/return-handling.svg --output check.png
```

The [AI guide](https://ryusui-hiro.github.io/document-svg/guide-ai.html#few-shot)
explains how to build a prompt like this for your own diagrams.
