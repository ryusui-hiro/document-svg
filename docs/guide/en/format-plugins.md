# Format plugins

A format plugin teaches `docsvg` a file format from outside this repository: a folder with a manifest that names the format and the command that reads it. `docsvg` finds the folder, registers the format and runs the command when a file of that format is converted.

Use one for a format of your own company or one whose licence does not fit this repository. Plugins are **unstable**: the manifest and the exchange with the command may change before they are declared stable. The `docsvg` binaries of a release load plugins; a `docsvg` built from source needs the cargo feature `format-plugins`, and the Node, Python and browser packages have no plugin support. An organisation can restrict plugins on its machines: see [For administrators](#enterprise).

> [!WARNING]
> **A plugin's command runs with your rights, without a sandbox.** Loading a plugin is running someone's program on your files. Load only plugins you trust, and read the manifest first: it names the program that will run.

## Before you begin {#before}

- A `docsvg` that loads plugins: a binary from a release, or one built with the feature (`cargo build --release --features format-plugins --bin docsvg`, `cargo install document-svg --locked --features format-plugins`). A build without the feature has no `--plugin-dir` flag and no `docsvg plugins`, and reads no plugin settings. `docsvg plugins` tells you which one you have.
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
| `formats[].command` | yes | The program to run. A bare name such as `python3` is found on `PATH`, and an absolute path is that program. Any other path (`./bin/read`, `bin/read`) is taken from the plugin folder; one that leaves the folder, directly or through a link, is refused. No shell is involved. |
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
  "trustedProjects": ["/srv/work/site-a"]
}
```

The settings folder is `$DOCSVG_CONFIG_DIR` when that is set, else `$XDG_CONFIG_HOME/docsvg`, else `~/.config/docsvg` (`%APPDATA%\docsvg` on Windows). A plugin that is merely present in `plugins/` is not loaded; `"name": false` switches one off.

**For a project: `.docsvg/settings.json`.** A project can carry plugins in `.docsvg/plugins/<name>/` and enable them in `.docsvg/settings.json` in the folder you run `docsvg` from. That file is read **only when your own settings file lists the project folder under `trustedProjects`**. Cloning a repository and running `docsvg` in it never runs the repository's commands by itself; an untrusted project's settings are skipped with a note on standard error.

When the same name appears twice, `--plugin-dir` wins over your settings, and your settings win over the project's. On a machine with a [managed policy](#enterprise), that policy wins over all three. `docsvg plugins` shows the outcome: see [See what loads and why](#plugins-command).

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
1 format(s) matched. A = drawn, B = traced, C = rebuilt, D = summary only; - = unavailable.
```

## See what loads and why {#plugins-command}

`docsvg plugins` lists every plugin it can find — those of `--plugin-dir`, those a settings file names, and those that merely sit in a `plugins/` folder — and says for each whether a conversion would load it, and why. It runs nothing.

```bash
docsvg plugins --plugin-dir examples/plugins
```

```text
Managed policy: none (/etc/docsvg/managed-settings.json does not exist)
Plugins:
  points-format 0.1.0  |  enabled  |  plugin-dir
    loaded for this run by --plugin-dir examples/plugins
    folder: /srv/work/document-svg/examples/plugins/points-format
    manifest sha256: 42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee
    folder sha256: fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a
    formats: points-format:points (.points)
```

The last word of a plugin's first line is the reason. `docsvg plugins --json` prints the same list for a program, with the reason as `reason` and the sentence as `detail`.

| Reason | Loaded | What it means |
|---|---|---|
| `plugin-dir` | yes | Named with `--plugin-dir` for this run. |
| `user-settings` | yes | Enabled in your `settings.json`. |
| `project-settings` | yes | Enabled in the `.docsvg/settings.json` of a project you trust. |
| `not-enabled` | no | Present in a `plugins/` folder; no settings file enables it. |
| `disabled-in-user-settings`, `disabled-in-project-settings` | no | Set to `false` in that file. |
| `untrusted-project` | no | The project's file enables it, and your settings do not list the project under `trustedProjects`. |
| `replaced-by-plugin-dir` | no | A plugin of the same name came from `--plugin-dir` and is used instead. |
| `missing`, `invalid-manifest`, `name-mismatch`, `invalid-name` | no | Enabled, but the folder or its manifest is not usable. A conversion stops with the same message. |
| `managed-plugins-disabled`, `managed-blocked`, `managed-not-allowed`, `managed-pin-mismatch`, `managed-plugin-dir-not-allowed`, `managed-project-settings-not-allowed` | no | The [managed policy](#enterprise) refuses it. |
| `managed-policy-invalid` | no | The managed settings file cannot be read, so nothing loads. |

## For administrators: the managed policy {#enterprise}

An organisation can decide what plugins may do on its machines with a **managed settings file**, in the manner of the managed settings of Claude Code. Its values win over the user's settings, a project's settings, `--plugin-dir` and a plugin's manifest. None of those can loosen it.

| System | File |
|---|---|
| Linux | `/etc/docsvg/managed-settings.json` |
| macOS | `/Library/Application Support/docsvg/managed-settings.json` |
| Windows | `C:\ProgramData\docsvg\managed-settings.json`; when that file does not exist, `%ProgramData%\docsvg\managed-settings.json` |

Create the folder and the file so that only administrators can write them (on Linux, owned by `root` with mode `0644`). `docsvg` does not check who owns the file. A machine without the file has no policy, and plugins behave as the rest of this page describes.

```json
{
  "plugins": {
    "enabled": true,
    "allowedPlugins": [
      "points-format",
      { "name": "acme-formats", "version": "1.4.0", "folderSha256": "fec5a51473f0196fda90b873e4bf8cbe009c6749ea68ac9abad80d1333a8b01a" }
    ],
    "blockedPlugins": ["old-reader"],
    "allowPluginDir": false,
    "allowProjectSettings": false,
    "maxTimeoutSeconds": 30,
    "maxOutputBytes": 8388608,
    "auditLog": "/var/log/docsvg/plugins.jsonl"
  }
}
```

| Key | Without it | What it does |
|---|---|---|
| `plugins.enabled` | `true` | `false` loads no plugin at all: not from settings, not from `--plugin-dir`. |
| `plugins.allowedPlugins` | every plugin | Only the plugins listed load. An entry is a name, or an object with `name` and optionally `version`, `sha256` and `folderSha256`; with those, only a copy with that `version` in its manifest, that SHA-256 of its `plugin.json` and that hash of its whole folder loads ([Pin a plugin](#pin)). Several entries for one name are alternatives. An empty list allows none. |
| `plugins.blockedPlugins` | none | Names that never load. A name on both lists is blocked. |
| `plugins.allowPluginDir` | `true` | `false` refuses `--plugin-dir`. |
| `plugins.allowProjectSettings` | `true` | `false` ignores the `.docsvg/settings.json` of every project, trusted or not. |
| `plugins.maxTimeoutSeconds` | 600 | The longest any plugin command may run, 1 to 600. A manifest's `timeoutSeconds` counts only while it is shorter. |
| `plugins.maxOutputBytes` | 64 MiB | The most a command may write to standard output. It can only lower the built-in limit. |
| `plugins.auditLog` | no log | An absolute path. Every run of a plugin's command adds one line to this file. |

**Order of precedence**, highest first:

1. The managed policy.
2. `--plugin-dir`.
3. Your `settings.json`.
4. The `.docsvg/settings.json` of a trusted project.

Neither settings file has a key that changes the policy: a `plugins` object in `settings.json` is ignored, and a file named `managed-settings.json` anywhere but the system folder is never read.

**When the policy refuses a plugin.** A plugin that a settings file enabled is left out, a `note:` on standard error says which key refused it, and the run goes on with the plugins that remain. A `--plugin-dir` that the policy refuses stops the run with an error, because the user asked for that plugin by name.

**A file that cannot be understood restricts everything.** When the managed settings file exists but cannot be read, is not JSON, has a value of the wrong type or has a key inside `plugins` that this `docsvg` does not know, no plugin loads. Every run that asks for a plugin stops with an error that names the file and the key. Runs that ask for no plugin convert as always. Unknown keys *beside* `plugins` are ignored, so that later versions can add sections.

### Pin a plugin {#pin}

`docsvg plugins` prints two hashes for each plugin. Copy the one you want into the plugin's entry of `allowedPlugins`.

| Key | Printed as | What it covers |
|---|---|---|
| `folderSha256` | `folder sha256` | Every file in the plugin folder: the manifest, the scripts, the data. **Use this one.** |
| `sha256` | `manifest sha256` | `plugin.json` only: the program, its arguments, the extensions. A changed script beside it still loads. |

The folder is hashed when the plugin loads and again right before each run of its command. When a file was changed, added or removed, the command is not started. To compute the value without `docsvg`, run this in the plugin folder (on macOS, with `shasum -a 256` for `sha256sum`):

```bash
find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
```

- **A folder that cannot be pinned** holds a symbolic link, a device or a socket, a name with a backslash or a control character, more than 10,000 files and folders, or more than 256 MiB. `docsvg plugins` says which. A plugin with a `folderSha256` in its entry does not load then.
- **A command that writes into its own folder** breaks its pin. Python does so when a script imports a module beside it (`__pycache__`): make the folder read-only, or run Python with `-B`.
- **What the hash leaves out**: programs and files outside the folder, such as the installed `python3`; file permissions; empty folders.
- **A file changed between the check and the start** of the command is not seen. Keep pinned plugins in a folder users cannot write, and set `allowPluginDir` to `false`.
- A `docsvg` from before this key refuses the whole policy as one it does not understand, and loads no plugin. Update `docsvg` first.

> [!WARNING]
> **The policy governs the `docsvg` command; it is not a sandbox.** A plugin that is allowed still runs with the user's rights. A user who can run another program — a `docsvg` they built themselves, for example — is not bound by the file. Use the operating system's controls for that.

`docsvg` reads the variable `DOCSVG_MANAGED_SETTINGS_FILE` in debug builds only, for its own tests. Released binaries ignore it; do not deploy a policy through it. In Rust, `PluginSources::managed_settings` names the file, and `PluginSources::from_environment` uses the system location.

### The audit log {#audit}

With `plugins.auditLog` set, each run of a plugin's command appends one JSON object on one line:

```json
{"time":"2026-12-21T11:51:29Z","event":"plugin-run","plugin":"points-format","version":"0.1.0","manifestSha256":"42e7cb5e0ed364e8262ec91a52e02c11a2badac14ba6e9dd0167e6dcb71b08ee","folderSha256":null,"format":"points-format:points","input":"/srv/work/demo.points","outcome":"ok","exitCode":0,"durationMs":25,"pages":1,"limit":null}
```

| Field | What it holds |
|---|---|
| `time` | When the run ended, in UTC. |
| `event` | `plugin-run`. |
| `plugin`, `version`, `manifestSha256` | The plugin, the version in its manifest (`null` when it has none) and the SHA-256 of the manifest. |
| `folderSha256` | The folder hash the policy pins the plugin to; `null` without such a pin. The command ran only if the folder had it. |
| `format` | The format id, `plugin:format`. |
| `input` | The absolute path of the input file. |
| `outcome` | `ok`; `failed` (exit status other than 0, or a crash); `limit` (a limit stopped it); `invalid-output` (the answer was not the expected JSON or a page was refused); `not-started` (the command could not be started, or its folder no longer had the pinned hash). |
| `exitCode` | The exit status; `null` when the command was stopped or never started. |
| `durationMs` | How long the run took. |
| `pages` | How many pages were accepted. |
| `limit` | `timeout`, `output-bytes`, `pages` or `page-size` when `outcome` is `limit`; otherwise `null`. |

The line never holds what the input file contained, nor anything the command wrote to standard output or standard error.

The file is opened before the command starts. When it cannot be opened — the folder is missing, or the user may not write there — the command is not started and the run fails. The users who run `docsvg` therefore need to be able to append to the file, which also means they could change it; where the log must be tamper-proof, make it append-only with the operating system's means or forward it to a collector.

Without a policy, `--verbose` prints the same line to standard error for one run:

```bash
docsvg demo.points --output out --plugin-dir ./points-format --verbose
```

## Limits {#limits}

| What | Limit | When it is passed |
|---|---|---|
| Input size | `--max-input-mib` | `safety limit exceeded`; the command is never started |
| Run time of the command | `timeoutSeconds`, or the managed `maxTimeoutSeconds` when that is shorter | the command is stopped; `safety limit exceeded` |
| Standard output | 64 MiB, or the managed `maxOutputBytes` when that is lower | the command is stopped; `safety limit exceeded` |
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
    builder = builder.plugin_with_limits(plugin, loaded.policy.limits())?;
}
let report = builder.build().convert_path("demo.points", "out", &Default::default())?;
```

`load_plugins` only reads manifests, and applies the managed policy of the machine; `loaded.policy` carries its caps and its audit log (`ConverterBuilder::plugin_with` takes an `AuditLog`). `survey_plugins` returns what `docsvg plugins` prints. `Plugin::load` and `plugins_in` load a folder without looking at any settings file or policy.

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
