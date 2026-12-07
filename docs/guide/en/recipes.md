# Recipes

Each recipe here is a complete integration for one real application, with runnable code you can copy, the output to expect and the mistakes to avoid. The [Python](python.md) and [Node.js](node.md) guides explain the API; these pages put it to work in a web framework, a container, a serverless function, a job queue, a site build and a document list.

Every sample was run against the released packages (`pip install document-svg`, `npm install document-svg`, version 2.1.0). Where a step could not be run here, the recipe says so.

:::cards
- [FastAPI upload endpoint](recipe-fastapi.md): Upload a document, get its pages as SVG, with size limits, a fixed thread pool and errors as HTTP status codes.
- [Flask upload endpoint](recipe-flask.md): The same endpoint in a few lines of Flask, for an existing WSGI app.
- [Next.js and Express routes](recipe-node-server.md): A Next.js route handler and an Express route on the Node.js binding's async `preview()`.
- [Docker image](recipe-docker.md): Small service images from the published wheel or npm package, for x86-64 and Arm.
- [Serverless functions](recipe-serverless.md): An AWS Lambda function triggered by uploads to S3, with cold starts and `/tmp` explained, and notes for Cloud Run.
- [Background job queue](recipe-queue.md): Large PDFs converted by RQ or BullMQ workers, cached by the report's `version`, with pages stored in S3.
- [Diagrams in a static site](recipe-static-site.md): Draw `.drawio` and `.bpmn` files as SVG while MkDocs, Docusaurus or Hugo builds the site.
- [Thumbnails for a document list](recipe-thumbnails.md): First-page thumbnails whose size is known before they load.
:::

## Choosing a recipe {#choosing}

| You have | Start with |
|---|---|
| A web app where people upload a file and see it at once | [FastAPI](recipe-fastapi.md), [Flask](recipe-flask.md) or [Next.js and Express](recipe-node-server.md) |
| Files of hundreds of pages, or many files at once | [Background job queue](recipe-queue.md) |
| Uploads that land in object storage | [Serverless functions](recipe-serverless.md) |
| A service you deploy as a container | [Docker image](recipe-docker.md), then one of the web recipes |
| Diagrams kept next to Markdown | [Diagrams in a static site](recipe-static-site.md) |
| A list or grid of documents | [Thumbnails for a document list](recipe-thumbnails.md) |

## What every recipe does {#common}

- **Limits for files from other people.** Each recipe lowers `max_input_bytes` (`maxInputBytes`), `max_pages` and `max_total_svg_bytes` from the defaults, which are sized for trusted files.
- **A bounded number of conversions at once.** In Python, conversion releases the GIL, so a fixed thread pool runs several at a time without blocking the server. In Node.js it runs on the libuv thread pool, so the event loop stays free.
- **Errors by kind, not by wording.** A limit, an unsupported format and a damaged file each map to their own HTTP status or job result. The recipes test the start of the message (`safety limit exceeded`, `unsupported input`, `invalid input`) or the Python exception type, as the [error tables](python.md#errors) describe.
- **Pages shown as images.** The SVG goes into an `<img>`, through a Blob URL or a URL of its own, never into `innerHTML`. See [Showing pages in a web page](web.md#safety).
- **Warnings shown to people.** `needs_review` (`needsReview`) and the per-page `warnings` travel with the pages, so the reader knows when a page is approximate.
