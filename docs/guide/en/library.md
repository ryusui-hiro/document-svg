# Keep and find converted files

`docsvg library` keeps each converted file in a folder of its own, remembers what it came from, and finds it again by title, tag or the original file's contents.

Use it when the same documents are converted again and again, when pages are linked from notes or web pages, or when an AI assistant should reuse an earlier conversion instead of starting over. For one-off conversions, `docsvg report.pdf --output preview/report` is still the simpler choice.

![A file is added with library add, which names it by its contents, options and docsvg version, converts it once into entries/<id>/ and reuses that folder the next time; list, find and show look entries up, path gives a page's path for links, and export and reverse copy pages out or back into Office; an AI assistant checks the library first](../../../site/assets/diagrams/library.en.svg)

## Before you begin {#before}

- `docsvg` 2.1.0 or later is on your `PATH`. See [Installation](installation.md#cli).
- Nothing else: the library folder is created the first time you add a file.

## Add a file {#add}

```bash
docsvg library add report.pdf --tag finance
```

```text
added 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
~/.local/share/document-svg/library/entries/61f0eae33ad95c45
```

The first line is the entry: its id, when it was converted, the format, the page count, the title and the tags. The second is the folder that holds the pages.

Run the same command again and nothing is converted:

```text
already in the library: 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
```

An entry is reused when three things match:

- **The bytes of the file.** A renamed or moved copy is the same entry; a file that changed by one byte is a new one.
- **The options that change the drawing:** `--precision`, `--no-metadata`, `--outline-embedded-pdf-text`, `--embed-drawio-source`, `--raster-tones`, `--raster-fidelity`, `--svgz` and `--stencils`. Editing a stencil file also counts. `--jobs` and the `--max-*` limits do not, because they decide whether a conversion succeeds, not what it draws.
- **The docsvg version.** After an upgrade the same file gets a new entry, drawn by the new version. The old entry stays until you remove it.

| Option | Use it when |
|---|---|
| `--title "Q3 report"` | The file name is not what you want to see in lists. The default title is the file name. |
| `--tag finance` | You want to find entries by subject later. Repeat it for more than one tag. |
| `--keep-source` | The original may move or be deleted. A copy goes into `source/` in the entry. |
| `--refresh` | You want to convert again anyway, for example after fixing a stencil by hand. The entry is replaced; its title and tags are kept. |
| `--json` | A script reads the result: the entry, its folder, whether it was reused and the conversion report. |

Every conversion option of `docsvg` works with `library add` too, such as `--stencils aws.xml` or `--raster-tones 1`.

## Where the library is {#location}

| | Folder |
|---|---|
| Linux and macOS | `$XDG_DATA_HOME/document-svg/library`, by default `~/.local/share/document-svg/library` |
| Windows | `%LOCALAPPDATA%\document-svg\library` |
| Any system | The `DOCSVG_LIBRARY` environment variable, or `--library DIR` on one command |

```text
library/
  entries/
    61f0eae33ad95c45/
      entry.json          what it is and where it came from
      conversion.json     the conversion report
      page-0001.svg
      page-0002.svg
      source/report.pdf   only with --keep-source
```

- Each entry folder is an ordinary docsvg output folder, so anything that reads one, `docsvg reverse` included, reads it.
- `entry.json` records the title, the tags, the source's name, path, size and SHA-256, the options, the docsvg version, the time of conversion, the page count, the warning count and the page files.
- There is no index file. Listing reads every `entry.json`, so copying an entry folder into another library, or deleting one by hand, needs no repair step.
- On Linux and macOS the library and `entries/` are created readable by you only (mode 700), because converted documents can be private.

## Find what you converted {#find}

```bash
docsvg library list                 # everything, newest first
docsvg library list finance         # title, file name, format or tag contains "finance"
docsvg library find report.pdf      # converted from a file with these exact bytes?
docsvg library show 61f0            # one entry, with the path of every page
```

- An id can be shortened to its first 4 or more characters, as long as only one entry starts with them.
- `find` exits with status 1 when the file is not in the library, so a script can test it: `docsvg library find report.pdf >/dev/null || docsvg library add report.pdf`. `library add` already does this check, so the test is only needed when you want to know without converting.
- Every command except `path`, `edit`, `export` and `remove` takes `--json`.

## Link pages {#reference}

`library path` prints the absolute path of an entry's folder, or of one page:

```bash
docsvg library path 61f0             # the folder
docsvg library path 61f0 --page 2    # .../entries/61f0eae33ad95c45/page-0002.svg
```

Use it to put a page into your notes:

```bash
page=$(docsvg library path 61f0 --page 1)
echo "![Q3 report, page 1]($page)" >> notes.md
```

Paths into the library are good for your own notes and tools. For anything you publish or share, copy the pages out first, so the link does not depend on your library staying where it is:

```bash
docsvg library export 61f0 --output site/report
```

A page in `site/` can then link it:

```html
<img src="report/page-0001.svg" alt="Q3 report, page 1">
```

`export` copies the pages and `conversion.json` into a new or empty folder. To turn the pages into a slide deck or another format, pass the entry folder to `docsvg reverse`:

```bash
docsvg reverse "$(docsvg library path 61f0)" --output report.pptx
```

## Use it from a script {#json}

```bash
docsvg library add report.pdf --json | jq -r '.directory'
docsvg library list --json | jq -r '.[] | select(.warning_count > 0) | .id'
```

The entry object has the same fields as `entry.json`. In Rust, the same operations are in `document_svg::library::Library`.

## Rename, tag and remove {#edit}

```bash
docsvg library edit 61f0 --title "Q3 report" --tag board --untag draft
docsvg library remove 61f0
```

`remove` deletes the entry folder, pages included. It does not touch the original file or anything you exported.

## Pitfalls {#pitfalls}

- **Warnings travel with the entry.** `list` shows `N warning(s)` for entries whose report has warnings, which means the pages are not a guaranteed visual reproduction. Read `conversion.json` in the entry before you rely on them.
- **The source path is a record, not a link.** `entry.json` keeps the path the file had when it was added. If the file moved, `find` still recognises it by its contents.
- **Upgrades add entries.** After you update docsvg, `list` can show two entries for one file. Remove the older one when you no longer need it.
- **The library is for one person.** Two `add` commands for the same file at the same time are safe: one of them keeps the entry. For a team, convert into a shared store as in the [job queue recipe](recipe-queue.md) instead.
- **Exports are not private.** Copies made with `export` or `reverse` get ordinary permissions in the folder you choose.

## Related pages {#related}

- [Command line](cli.md): converting without a library, every option, `reverse` and `transform`.
- [Reading conversion reports](reports.md): what `conversion.json` contains.
- [AI assistants](installation.md#assistants): installing the Claude Code and Codex plugin, which looks in the library before it converts.
