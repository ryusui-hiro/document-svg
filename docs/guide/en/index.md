# document-svg documentation

document-svg turns documents, diagrams, drawings and images into SVG, one file per page, on your own machine. You can call it from a terminal, from Python, from Node.js, from Rust, inside a browser, from a CI job or from an AI assistant. This documentation shows how to install it for each of those, how to do common jobs with it, and how it works, so that you can tell what to expect from a conversion.

> [!TIP]
> New here? [Features at a glance](capabilities.md) shows in one page what goes in and what comes out. Then read [Installation](installation.md) and the [Quickstart](quickstart.md); both take about five minutes.

:::cards
- [Features at a glance](capabilities.md): Every kind of file it reads, what comes out, the way back to Office and CAD, and what it does not do.
- [Installation](installation.md): Install the command, the Python package, the npm package or the Rust crate, check it, and build from source.
- [Quickstart](quickstart.md): Convert your first file, read the report, and show the pages in a web page.
- [How-to guides](cli.md): Practical guides for one job each: batch conversion, web apps, notebooks, CI, images, AI prompts.
- [Guides by file type](office.md): What PDF and Office files, diagrams, and CAD, PCB and 3D files each become, and which options matter for them.
- [Recipes](recipes.md): Copy-ready integrations: FastAPI, Flask, Next.js and Express routes, Docker, AWS Lambda and Cloud Run, job queues, static-site builds and thumbnails.
- [Concepts](concepts.md): What happens during a conversion, what the warnings mean, and what document-svg does not promise.
- [Reading conversion reports](reports.md): Every field of `conversion.json`, what warnings mean, and how to act on them in code.
- [Frequently asked questions](faq.md): Short answers about privacy, licensing, fonts, scans, safety, limits and threads.
- [Inside document-svg](internals.md): For contributors: the pipeline, the page model, the repository map, and how to add a format.
- [Reference](https://ryusui-hiro.github.io/document-svg/reference.html): Every function, option, default and error, for the command, Node.js, Python and Rust.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): More than 260 input formats, with how faithfully each one is drawn.
:::

## What you can build with it {#what}

| Job | Start here |
|---|---|
| Convert files in a terminal or a shell script | [Command line](cli.md) |
| Show uploaded PDF, Word, Excel or PowerPoint files in a web app | [Node.js](node.md), [Showing pages in a web page](web.md) |
| Convert files in a Python script, a notebook or a FastAPI service | [Python](python.md) |
| Build conversion into a Rust program | [Rust](rust.md) |
| Preview the documents changed by a pull request | [CI and GitHub Actions](ci.md) |
| Turn a picture, a scan or an AI-generated image into smooth outlines | [Images to SVG](images.md) |
| Give an AI model documents and diagrams as text it can read and imitate | [SVG for AI prompts](ai.md) |
| See what worked and what did not on real published files | [Results on real documents](real-documents.md) |
| Know what a PDF, Word, Excel or PowerPoint file will look like | [PDF and Office documents](office.md) |
| Publish draw.io, BPMN or Mermaid diagrams and keep them editable | [Diagrams](diagrams.md) |
| Show DXF drawings, STEP parts, IFC buildings or circuit boards without CAD software | [CAD, PCB and 3D](cad.md) |
| Add an upload preview, a job queue or a docs build to a real application | [Recipes](recipes.md) |
| Decide in code which pages a person should check | [Reading conversion reports](reports.md) |
| Fix a reader or add a new format | [Inside document-svg](internals.md) |

## Which package do I need? {#packages}

All packages contain the same converter, written in Rust. They differ only in where you call it from.

| Package | Install | Use it from |
|---|---|---|
| `docsvg` command | `cargo install document-svg --locked`, or a ready-made file from GitHub Releases | Terminal, shell scripts, CI, AI assistants |
| PyPI `document-svg` | `python -m pip install document-svg` | Python 3.10 or newer |
| npm `document-svg` | `npm install document-svg` | Node.js 18 or newer, Electron |
| crates.io `document-svg` | `cargo add document-svg` | Rust programs |
| Browser viewer | Built from the repository | A web page, with no server |

## Three things that are true everywhere {#promises}

- **Your files stay on your machine.** Nothing is uploaded and there is no account, key or network access. You can use it with confidential files and on machines with no internet connection.
- **Files are read, never run.** Macros, scripts, external links and remote images in a document are not executed or fetched.
- **What could not be drawn is reported.** Every conversion writes a report. When something was approximated or left out, the report says so, page by page.

## Getting help {#help}

- A quick question: the [FAQ](faq.md) may already answer it.
- Something does not look right: open an [issue](https://github.com/ryusui-hiro/document-svg/issues) with the file (or a smaller file that shows the same problem) and the `conversion.json` report.
- A security problem: follow [SECURITY.md](https://github.com/ryusui-hiro/document-svg/blob/main/SECURITY.md) instead of opening a public issue.
- Every release and what changed in it: [CHANGELOG.md](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md).
