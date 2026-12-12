# Annotation sessions

`docsvg session` keeps the state an app or an MCP host needs around a document viewer (what is shown, what is selected, what a model proposed, what a person decided and what is not yet stored) as JSON that only typed commands change.

Use it when you embed a viewer in a review app, a desktop tool or an agent host and want the same answers in every runtime: whether an approval still applies, what to ask a person again after the layout changed, and what would be lost if the session ended now. It builds on [anchors and annotations](annotations.md) and does not change them.

## Before you begin {#before}

- A `docsvg` newer than 2.3.0 is on your `PATH`. See [Installation](installation.md#cli).
- A document described by `docsvg manifest` (see [Describe a document](annotations.md#manifest)), or the JSON `indexDocument` returns.
- Authentication is yours: a session holds the permissions the host grants, never credentials.

## Open a session {#open}

```bash
docsvg manifest drawing.pdf --output anchors/drawing --document-id drawing
docsvg session open --manifest anchors/drawing/manifest.json \
  --session-id s-1 --level review --allow-output annotations \
  --annotations notes.json --expires-at 2026-12-12T18:00:00Z --output s-1.json
docsvg session replay s-1.json commands.json \
  --manifest anchors/drawing/manifest.json --output s-1.json
```

`s-1.json` is the session: keep it where the app keeps its state. `replay` applies a JSON array of commands in order and prints one outcome per command; `apply` takes one. The exit status is 1 when a command was refused, and the session file is still written with every command that was applied.

```json
{
  "schemaVersion": "1.0", "requestId": "r-3", "sessionId": "s-1", "documentId": "drawing",
  "type": "approve", "annotationId": "valve-note",
  "expectedRevision": 1, "expectedDisplayRevision": "sha256:ddfc1a04…",
  "actor": { "id": "k.sato", "kind": "person" }, "at": "2026-12-12T10:02:00Z"
}
```

## Commands and outcomes {#commands}

| Command | Does | Answered by |
|---|---|---|
| `read` | A snapshot; also allowed after the session closed | `sessionRead` |
| `view` | The page shown, its CSS size, device pixel ratio and turn | `viewChanged` |
| `select` | Selectors, or a `region` drawn in a view, stored in page points | `selectionChanged` |
| `propose` | An undecided proposal, merged without overwriting what a person made | `proposalChanged` |
| `edit` | Add, change or `remove` an annotation | `proposalChanged` |
| `approve`, `reject` | A person's decision, with the evidence it was made on | `decisionMade` |
| `save`, `confirmSave` | Ask the host to store the set; the host confirms the revision it stored | `saveRequested`, `saved` |
| `export` | `annotations`, `decisions`, `jsonl`, `w3c`, `coco` or `yolo`, if granted | `exported` |
| `renew`, `sourceRevised`, `end`, `expire` | The host's lifecycle | `permissionsChanged`, `sourceRevised`, `sessionEnded`, `sessionExpired` |

Every outcome is `applied`, `duplicate` or `rejected` with a code. A refused command changes nothing and is answered by a `commandRejected` event:

| Code | Means |
|---|---|
| `stale_revision` | `expectedRevision` is not the current annotation revision: another person or host changed the set first. Read, then decide again. |
| `display_mismatch` | The command was made on another layout, or the document passed is another layout. |
| `revision_required` | A change without `expectedRevision` or `expectedDisplayRevision`. |
| `request_conflict` | A request id already used for a different command. The same command sent again is a `duplicate` and gets its first events. |
| `session_mismatch`, `document_mismatch` | For another session or document; the message says when the session was replaced. |
| `permission_denied`, `page_out_of_range`, `output_not_allowed` | Not granted. |
| `session_closed`, `session_expired` | Ended, superseded or past `expiresAt`. |
| `target_unresolved`, `document_required`, `not_found`, `invalid_annotation`, `invalid_command`, `unsupported_version` | The command cannot be checked or is malformed. |

The JSON Schemas are `schemas/1.0/session.schema.json`, `command.schema.json` and `event.schema.json`. `docsvg session validate file.json` checks any of them.

## Source, display and annotation revisions {#identities}

```bash
docsvg session identity --manifest anchors/drawing/manifest.json
```

| Identity | Field | Changes when |
|---|---|---|
| Source | `sourceSha256` | The bytes change. |
| Display | `displayRevision` | The layout changes: a page size, the page text, or any element's id, box, text or visibility. |
| Annotation | `annotations.revision` | The annotation set changes. |

The display revision leaves out the converter version and options: the same layout drawn by a newer docsvg is the same display, and a table row moved by the same version is not. Zoom, device pixel ratio and turning the page are view state; a region drawn in any of them is stored in page points and selects the same elements.

## Permissions {#permissions}

| `--level` | Allows |
|---|---|
| `read-only` | `read`, `view`, `export` |
| `select-only` | also `select` |
| `review` | also `propose`, `approve`, `reject`, `save`, `confirmSave` |
| `edit` | also `edit` |

`--page` limits the pages (default: all), and `--allow-output` lists what `export` may write; nothing is exported unless granted. `renew` can only narrow the permissions of a running session: a wider grant is a new session.

## When the layout changes {#layouts}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg session reopen s-1.json --manifest anchors/v2/manifest.json \
  --session-id s-2 --level review --output s-2.json
```

```text
s-2 on another display; 3 decision(s) kept, 0 in force
specify again on this display: p-110-rect, p-110-cell, p-85
```

`reopen` re-creates a session on a document, after a reload or a new conversion. On the same display, decisions stay in force and unsaved changes carry over. On another display none is in force: every decision is kept as a record of what was approved where, decided annotations go back to `needs_review`, and `respecify` lists each one with the old evidence text and what its selectors point at now, for a person to confirm. Unsaved changes made on the old display are kept in `recovered`, not applied. Re-creating the session on the first display again restores its decisions as they were.

The fixtures in `tests/fixtures/sdk-session` show why: on layout B a table row moved, so the rectangle approved over "Inlet pressure 110 kPa" still lies on the page but covers nothing.

## Saving and ending {#save}

`save` answers with `saveRequested`: the annotation set and what is unsaved since `baseRevision`. Store it atomically only if your stored revision is still `baseRevision`, then send `confirmSave` with the revision you stored. `end`, expiry and `sourceRevised` answer with what is still unsaved: each change with the annotation before and after, and each decision, so nothing a person did is lost silently.

## From code and agents {#api}

```js
const { indexDocument, openSession, applySessionCommand, reopenSession } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
let session = openSession(document, { sessionId: 's-1', permissions: { level: 'review', outputs: ['annotations'] } })
const { session: next, outcome } = applySessionCommand(session, command, document)
```

- **Rust:** `document_svg::sdk::session::DocumentSession` (`open`, `apply`, `reopen`, `unsaved`), `reduce` and `replay`.
- **Node.js:** `sessionIdentity`, `openSession`, `applySessionCommand`, `replaySession`, `reopenSession`, `validateSession`.
- **WebAssembly:** the same in snake case, after `index_document`.
- **MCP:** `read_session` and `validate_session` read and check a session and dry-run commands on a copy; they write nothing.
- **Python:** not exposed; run `docsvg session`.

## Without MCP Apps, a native build or a network {#fallbacks}

- **MCP host without MCP Apps:** the session tools answer in text and JSON. The host keeps the session and applies commands with one of the runtimes above.
- **No native build:** the WebAssembly build runs the same reducer in a page, on documents indexed from bytes.
- **No network:** nothing in a session needs one. Times come from the commands, never from a clock.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A new rendition id is not a new layout, and the same one is not the same layout.** Compare `displayRevision`.

> [!WARNING]
> **A rectangle that still resolves may cover something else.** After a layout change, ask a person about every entry in `respecify`; never copy its `check` into the annotation.

> [!WARNING]
> **Keep the session the reducer returned.** Applying a command to an older copy is refused as stale or answered as a duplicate; it is never merged.

## Related pages {#related}

- [Anchors and annotations](annotations.md): Selectors, sidecars and re-anchoring.
- [Command line](cli.md): Every `docsvg` subcommand.
- [Node.js](node.md): The package these functions are in.
- [SVG for AI prompts](ai.md): The MCP server and its tools.
