---
description: Check whether docsvg reads or writes a file format, and how faithfully.
argument-hint: <extension, product name or category>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Grep
---

Look up format support.

Arguments: `$ARGUMENTS`

Run, with the user's query (an extension such as `vsdx`, a product name such as
`AutoCAD`, or a category such as `CAD`; omit it to list the categories):

```bash
${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh formats <query> --details
```

Report, for each match, whether it converts to SVG and back, the grade
(`A` faithful, `B` traced, `C` rebuilt, `-` unavailable) and the fidelity notes
that matter for the user's file. If docsvg answers "unexpected argument"
(a build older than 2.1.0), search
`${CLAUDE_PLUGIN_ROOT}/skills/document-svg/references/format-limits.md` for the
extension instead, and suggest updating docsvg. Exit code 69 means docsvg is not installed:
suggest `/document-svg:setup`.
