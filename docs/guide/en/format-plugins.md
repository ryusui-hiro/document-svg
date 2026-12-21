# Format plugins

A format plugin teaches `docsvg` a file format from outside this repository: a folder with a manifest that names the format and the command that reads it. `docsvg` finds the folder, registers the format and runs the command when a file of that format is converted.

Use one for a format of your own company or one whose licence does not fit this repository. Plugins are **unstable**: they need a `docsvg` built with the cargo feature `format-plugins`, which the released binaries and packages do not have, and the manifest and the exchange with the command may change before they are declared stable.

> [!WARNING]
> **A plugin's command runs with your rights, without a sandbox.** Loading a plugin is running someone's program on your files. Load only plugins you trust, and read the manifest first: it names the program that will run.

## Before you begin {#before}

- A `docsvg` built with the feature: `cargo build --release --features format-plugins --bin docsvg`. A build without it has no `--plugin-dir` flag and reads no plugin settings.
- Whatever the plugin's command needs. The sample plugin needs Python 3.
- To register a format from Rust code instead of a command, see [A format outside the repository](contributing-format.md#external).

## Try the sample plugin {#quick}

The repository has a small plugin in `examples/plugins/points-format/`. It reads a text file of `x y` pairs and draws each as a dot.

```bash
cargo build --release --features format-plugins --bin docsvg
printf '20 20\n100 80\n180 150\n' > demo.points
target/release/docsvg demo.points --output demo-out --plugin-dir examples/plugins/points-format
```

```text
converted Points 1 page(s) to demo-out in 41 ms
```

`demo-out/` holds `page-0001.svg` and `conversion.json`, as for any other format. The report's `source_format` is `points-format:points`: the plugin's name, a colon and the format's id.

## The plugin folder {#folder}

```text
points-format/
├── .docsvg-plugin/
│   └── plugin.json
└── convert.py
```

The manifest is `.docsvg-plugin/plugin.json`, and nothing else belongs in `.docsvg-plugin/`. Everything else — the command's script or binary — sits beside it in the plugin folder.

```json
{
  "name": "points-format",
  "version": "0.1.0",
  "description": "Draws a text file of `x y` pairs as dots.",
  "formats": [
    {
      "id": "points",
      "name": "Points",
      "extensions": ["points"],
      "command": "python3",
      "args": ["${DOCSVG_PLUGIN_ROOT}/convert.py", "${DOCSVG_INPUT}"],
      "timeoutSeconds": 30
    }
  ]
}
```

| Key | Required | What it is |
|---|---|---|
| `name` | yes | The plugin's name: lower-case letters, digits and hyphens. It comes before every format id (`points-format:points`) and is the name a settings file enables. |
| `version`, `description` | no | Shown in `docsvg formats` and in error messages. |
| `formats[].id` | yes | The format's id inside the plugin: lower-case letters, digits and hyphens. |
| `formats[].name` | yes | The name people see: in reports, in `data-source-format` and in messages. |
| `formats[].extensions` | yes | Extensions without the dot. An empty list makes a format that only `--format` can name. |
| `formats[].command` | yes | The program to run. `./bin/read` is a path inside the plugin folder (one that leaves the folder is refused); anything else is a program found on `PATH`. No shell is involved. |
| `formats[].args` | no | Arguments. `${DOCSVG_PLUGIN_ROOT}` and `${DOCSVG_INPUT}` are replaced; when no argument has `${DOCSVG_INPUT}`, the input path is added as the last one. |
| `formats[].timeoutSeconds` | no | How long the command may run: 1 to 600, 60 when left out. |

Keys `docsvg` does not know are ignored, so a manifest written for a later version still loads.

## What the command does {#command}

`docsvg` starts the command directly, in the plugin folder, with standard input closed, and waits for it.

| It receives | |
|---|---|
| Its arguments | As the manifest lists them, with the absolute path of the input in place of `${DOCSVG_INPUT}`. |
| `DOCSVG_PLUGIN_ROOT` | The plugin folder, as an absolute path. |
| `DOCSVG_INPUT` | The input file, as an absolute path. The command reads it itself. |
| `DOCSVG_PROTOCOL` | `1`. |
| `DOCSVG_MAX_PAGES` | The page limit of this run (`--max-pages`). |
| `DOCSVG_MAX_OUTPUT_BYTES` | How much it may write to standard output. |

It answers by writing one JSON object to standard output and exiting with status 0:

```json
{
  "protocol": 1,
  "pages": [
    { "svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\">…</svg>" }
  ],
  "warnings": ["line 4 is not an `x y` pair"]
}
```

- `protocol` must be `1`.
- `pages` holds one SVG document per page, in order.
- `warnings` is optional: what the reader left out or could not read, for the report.

To report a failure, write the reason to standard error and exit with another status. `docsvg` fails the conversion and shows the first 2,000 characters of what was written.

Each page goes through the same reader as an `.svg` input before it is written, so the same rules apply: scripts and other active content are refused, and what that reader does not draw is not drawn. A plugin gets the fidelity of `docsvg drawing.svg`, not a pass-through. A reader that needs the full page model is written in Rust instead ([A format outside the repository](contributing-format.md#external)).

## Load a plugin {#load}

Nothing is loaded unless you ask for it, in one of three ways.

**For one run: `--plugin-dir`.** Pass the plugin folder, or a folder whose direct subfolders are plugins. Repeat the flag for more.

```bash
docsvg demo.points --output out --plugin-dir ./points-format
docsvg demo.points --output out --plugin-dir ./all-my-plugins
```

**For every run: your settings file.** Put the plugin in `plugins/<name>/` inside your settings folder and enable it by name in `settings.json` there:

```json
{
  "enabledPlugins": { "points-format": true },
  "trustedProjects": ["/home/me/work/site-a"]
}
```

The settings folder is `$DOCSVG_CONFIG_DIR` when that is set, else `$XDG_CONFIG_HOME/docsvg`, else `~/.config/docsvg` (`%APPDATA%\docsvg` on Windows). A plugin that is merely present in `plugins/` is not loaded; `"name": false` switches one off.

**For a project: `.docsvg/settings.json`.** A project can carry plugins in `.docsvg/plugins/<name>/` and enable them in `.docsvg/settings.json` in the folder you run `docsvg` from. That file is read **only when your own settings file lists the project folder under `trustedProjects`**. Cloning a repository and running `docsvg` in it never runs the repository's commands by itself; an untrusted project's settings are skipped with a note on standard error.

When the same name appears twice, `--plugin-dir` wins over your settings, and your settings win over the project's.

## Which file goes to a plugin {#detection}

A plugin cannot take a file away from a built-in format. The built-in checks on the file name and its extension run first; a plugin's extension is looked up only when none of them decided; the built-in content sniffing runs after that.

Loading fails, before any command runs, when a plugin registers:

- an extension a built-in format uses, such as `.pdf`, `.xml` or `.json`;
- an extension another loaded plugin registers.

For a file without an extension, or with one a built-in format owns, name the format:

```bash
docsvg survey.xml --output out --plugin-dir ./points-format --format points-format:points
```

## List the formats {#formats}

`docsvg formats` lists the formats of loaded plugins after the built-in ones, marked `plugin`. Without a plugin its output is what it always was.

```bash
docsvg formats points --plugin-dir examples/plugins
```

```text
.points  |  to SVG: plugin  |  from SVG: -  |  plugin points-format 0.1.0 (points-format:points, Points)
1 format(s) matched. A = faithful, B = traced, C = rebuilt; - = unavailable.
```

## Limits {#limits}

| What | Limit | When it is passed |
|---|---|---|
| Input size | `--max-input-mib` | `safety limit exceeded`; the command is never started |
| Run time of the command | `timeoutSeconds` | the command is stopped; `safety limit exceeded` |
| Standard output | 64 MiB | the command is stopped; `safety limit exceeded` |
| Pages | `--max-pages` | `safety limit exceeded` |
| Each page | the checks of an `.svg` input | `invalid input` |
| Exit status other than 0, or a crash | | an error with the start of standard error |

A failed conversion publishes nothing: the output folder is not created.

`docsvg` stops the command it started. It does not follow processes that command starts, though it never waits for them either. What the command does while it runs — files it opens, network it uses — is not limited.

## From Rust {#rust}

With the feature on, the library loads the same folders:

```rust
use document_svg::plugin::{Converter, PluginSources, load_plugins};

let loaded = load_plugins(&PluginSources::from_environment(vec!["./points-format".into()]))?;
let mut builder = Converter::builder();
for plugin in &loaded.plugins {
    builder = builder.plugin(plugin)?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` only reads manifests. `Plugin::load` and `plugins_in` load a folder without looking at any settings file.

## Where plugins do not apply {#scope}

- `docsvg mcp`, `docsvg library add`, `docsvg prompt` and the other subcommands convert with the built-in formats only.
- The Node, Python and browser packages have no plugin support.
- Plugins read files into SVG. There is no plugin for `docsvg reverse`.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Printing anything else to standard output.** A debug `print` before the JSON makes the answer unreadable. Send diagnostics to standard error.

> [!WARNING]
> **Relative paths in the command.** The command runs in the plugin folder, not where `docsvg` was started. Use the absolute input path it is given, and `${DOCSVG_PLUGIN_ROOT}` for its own files.

> [!WARNING]
> **Reading without a bound.** `--max-input-mib` is checked before the command starts, but the command's own loops and memory are its own. Cap what it reads, as [Limits every reader enforces](contributing-format.md#limits) describes for built-in readers.

> [!WARNING]
> **Expecting an extension to be overridden.** A plugin for `.xml` files does not load. Give the files another extension or use `--format`.

## Related pages {#related}

- [Contributing a format](contributing-format.md): Adding a reader to the repository, or registering one from Rust.
- [Use the command line](cli.md): Every option of `docsvg`.
- [Conversion reports](reports.md): What `conversion.json` holds.
