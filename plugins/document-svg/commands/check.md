---
description: Check SVG you or another model wrote - markup, unsafe content, shapes off the page, text overflowing its box or overlapping - draw it as PNG, look at it, and fix what is wrong.
argument-hint: <svg-file|svg-dir> [--png preview.png]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Edit
---

Check SVG before handing it over. Generated SVG usually goes wrong in the same
few ways: labels longer than their boxes, labels drawn on top of each other,
shapes placed off the page, and markup that does not parse.

Arguments: `$ARGUMENTS`

1. Run, adding `--png <path>.png` beside a single file when none was given:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh check <svg-or-dir> [--png PREVIEW.png] --json
   ```

   Exit status 0 means no findings, 1 means findings, 2 means a file could
   not be read or drawn.
2. Read the PNG and look at it. Findings are estimates from font sizes, and
   the picture is what decides: say which findings are real.
3. When the user asked for a fix, edit the SVG for the real findings only:
   widen the box or wrap the label into `<tspan>` lines, move overlapping
   labels apart, bring shapes back inside the `viewBox`, remove scripts and
   external references. Then run step 1 again. Stop after three rounds and
   report what is left.
   A `media:` line means the SVG moves or plays sound as code (such as
   Qwen-SVG output): the PNG is the frame at `--at SECONDS` (the start by
   default); `docsvg media FILE.svg --frames DIR --at 1,3` draws more moments
   and `--wav FILE.wav` decodes the sound. Fix `audio-code` findings in
   the window's attributes only, and keep a script that plays the audio when
   the user wants the sound, telling them it must be opened on its own or in a
   sandboxed frame.
   When the SVG was traced or redrawn from a picture, add
   `--reference PICTURE --diff DIFF.png` and fix what the red differences show.
   When it is an edit of an earlier file, add `--before OLD.svg --allow IDS`
   with the ids that were to change, and undo any `unexpected-edit`.
4. Report the findings you fixed, the ones you judged false, and the final
   result.
