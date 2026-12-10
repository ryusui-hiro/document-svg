---
description: Keep converted files in the docsvg library and find, link, export or remove them later, without converting the same file twice.
argument-hint: add <file> [--tag T] | list [query] | find <file> | show <id> | path <id> [--page N] | export <id> --output <dir> | edit <id> ... | remove <id>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Glob
---

Work with the docsvg library: one folder per converted file, found again by
title, tag or the original file's contents.

Arguments: `$ARGUMENTS`

The first argument is the operation. With none, list the library. Run every
operation as:

```bash
${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh library <operation> [arguments] --json
```

(`path`, `edit`, `export` and `remove` take no `--json`.)

- `add <file> [--title T] [--tag T]... [--keep-source] [conversion options]`:
  converts the file into the library, or reuses the entry that already holds
  the same bytes converted with the same options and docsvg version. Report
  whether it was reused, the entry id, the folder, `page_count` and
  `warning_count`; when a conversion ran, report every warning in `report`
  exactly as for `/document-svg:convert`.
- `list [query]`: entries newest first, filtered by title, file name, format or
  tag. Show id, title, format, pages, warnings and tags as a short table.
- `find <file>`: entries converted from a file with the same contents. Exit
  status 1 means it is not in the library.
- `show <id>`, `path <id> [--page N]`: the entry and the absolute paths of its
  pages. An id can be shortened to its first 4 or more characters.
- `export <id> --output <new-dir>`: copy pages and `conversion.json` out, for
  anything that will be shared or published.
- `edit <id> [--title T] [--tag T] [--untag T]`, `remove <id>`: change labels,
  or delete the entry and its pages. Confirm with the user before `remove`;
  it cannot be undone. It never touches the original file or exported copies.

An entry with `warning_count` above zero is not a guaranteed visual
reproduction; say so when you use its pages. Entries made by an older docsvg
stay until removed, so one file can appear twice after an upgrade.

If docsvg reports an unexpected argument or tries to convert a file named
`library`, the installed build predates the library: say so and suggest updating docsvg
(`/document-svg:setup`). Exit code 69 means docsvg is not installed.
