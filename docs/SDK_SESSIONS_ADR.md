# ADR 0002: Annotation sessions for embedded apps and MCP hosts

- Status: accepted (schema 1.0)
- Issue: #138
- Builds on: [ADR 0001](SDK_ANCHORS_ADR.md) (#120) for manifests, element
  indexes, selectors and annotations, and on the capability table and error
  codes of #159. Nothing of those is redefined here.
- Code: `src/sdk/session.rs` (Rust), `docsvg session` (CLI), the MCP tools
  `read_session` and `validate_session`, the Node.js functions `openSession`,
  `applySessionCommand`, `replaySession`, `reopenSession`, `validateSession`
  and `sessionIdentity`, and the WebAssembly functions of the same names in
  snake case
- Schemas: `schemas/1.0/session.schema.json`, `command.schema.json`,
  `event.schema.json`
- Fixtures: `tests/fixtures/sdk-session/` (written by
  `scripts/generate-session-fixtures.py`; the example sessions in `sessions/`
  and `expected/` are written by `tests/sdk_session.rs`)

## Context

An app that embeds a document viewer, or an MCP host that shows one, needs
more than a sidecar file: it needs to know which document and which layout a
person is looking at, what they selected, what a model proposed, what a
person decided, what is not yet stored, and what the host allowed. Without a
contract each host invents its own, and the dangerous case is silent: an
approval made on one layout applied to another where the same coordinates
now cover a different row.

## Decision

### A session is a value, changed only by a pure reducer

`DocumentSession` is plain JSON the host keeps (in memory, its database, the
browser's storage). `reduce(session, command, document) -> (session,
outcome)` is deterministic: it reads no clock, network or file, and the same
session, command and document always give the same result. Times come from
the command's `at`. Rejected commands change nothing, with one exception: a
command that arrives at or after `expiresAt` expires the session.

### Three identities, kept apart

| Identity | Field | Changes when |
|---|---|---|
| Source | `source.sourceSha256` | The bytes of the source change. |
| Display | `display.displayRevision` | The layout changes: page sizes, viewBox, the SVG matrix, page text, or any element's id, parent, type, role, box, quad, text, text range or visibility. |
| Annotation | `annotations.revision` | The annotation set changes. |

The display revision is `sha256:` over a canonical, positional encoding of
the manifest and element indexes. It deliberately leaves out the converter
version and options digest: a new docsvg that draws the same layout keeps
the display, and the same version with a moved table row does not. The
rendition id and converter stay in the session to trace a change, never as
proof that two layouts are the same. Zoom, device pixel ratio and turning
the page in a viewer are view state (`view`), not part of the display:
selections made in any of them are stored in page points and resolve to the
same elements.

### Commands and events

Commands are `read`, `view`, `select`, `propose`, `edit`, `approve`,
`reject`, `save`, `confirmSave`, `export`, `renew`, `sourceRevised`, `end`
and `expire`. Each carries `schemaVersion`, `requestId`, `sessionId` and
`documentId`. Commands that change annotations (`propose`, `edit`,
`approve`, `reject`, `save`) must also carry `expectedRevision` and
`expectedDisplayRevision`.

Events are `sessionRead`, `viewChanged`, `selectionChanged`,
`proposalChanged`, `decisionMade`, `saveRequested`, `saved`, `exported`,
`permissionsChanged`, `sessionEnded`, `sessionExpired`, `sourceRevised`
and `commandRejected`. Events of applied commands are numbered by the
session's `sequence`.

The checks run in this order, and the first that fails gives the rejection
code: malformed (`invalid_command`), version (`unsupported_version`), session
(`session_mismatch`; the message says when the session was replaced by a
re-created one), document (`document_mismatch`), request id
(`duplicate` outcome for the same content, `request_conflict` for different
content), closed (`session_closed`; `read` is still allowed), expiry
(`session_expired`), permission (`permission_denied`), display
(`display_mismatch`, `revision_required`), annotation revision
(`stale_revision`, `revision_required`), then the command's own checks
(`page_out_of_range`, `output_not_allowed`, `document_required`,
`target_unresolved`, `not_found`, `invalid_annotation`).

Resends and concurrent hosts are told apart by content: a request id seen
before with the same canonical command (keys sorted) is a resend and gets
the events it got the first time; the same id with other content is a
conflict; another id with an old `expectedRevision` is a concurrent change
and is refused as stale. Nothing is merged silently.

### Permissions

| Level | Allows |
|---|---|
| `read-only` | `read`, `view`, `export` |
| `select-only` | also `select` |
| `review` | also `propose`, `approve`, `reject`, `save`, `confirmSave` |
| `edit` | also `edit` |

`renew`, `sourceRevised`, `end` and `expire` are the host's and need no
level. `pages` limits which pages may be shown or acted on; `outputs` lists
what `export` may write (`annotations`, `decisions`, `jsonl`, `w3c`, `coco`,
`yolo`), and nothing is exported unless granted. A running session can only
narrow its permissions (`renew`); a wider grant needs a new session. The
session never holds credentials: authentication stays with the host.

### Decisions belong to the display they were made on

`approve` is refused unless the target resolves to exactly one place on the
session's display; the decision records the source hash, display revision,
page, annotation and target revisions, the selectors, and the evidence (box,
element ids, text). Decisions are never removed or rewritten.

`reopen` re-creates a session on a document. On the same display, every
decision that still matches its annotation's page and selectors is in force,
and unsaved changes carry over. On another display (or another source
revision) no decision is in force: decided annotations go back to
`needs_review`, each is listed in `respecify` with the old evidence text and
what its selectors now resolve to (shown to a person, never applied), and
unsaved changes are rolled back to the stored revision and kept in
`recovered`. Going back to the first display restores its decisions as they
were. A geometric selector that still "resolves" on the new layout is the
reason this is not automatic: in the fixtures the approved rectangle over
"Inlet pressure 110 kPa" lies over an empty band on layout B.

### Saving is two-phase

`save` emits `saveRequested` with the set and what is unsaved; the host
stores it atomically if the stored revision is still `baseRevision`, then
sends `confirmSave { revision }`, which marks changes and decisions up to
that revision as persisted. `end`, expiry and `sourceRevised` return what is
still unsaved: each change with the annotation before and after, and each
decision.

## Responsibility boundaries

| The session does | The host does |
|---|---|
| Check every command against the permissions, revisions and display | Authenticate people and grant permissions |
| Record decisions with evidence, keep every one | Show the evidence and ask a person |
| Say what is unsaved and what to specify again | Store the session and the annotations |
| Map view regions to page points | Draw the viewer, handle input |

## Runtimes and fallbacks

The Rust crate, Node.js, the browser build and `docsvg session` apply
commands. The Python binding does not expose sessions; Python hosts run
`docsvg session`. The MCP server reads and validates sessions and dry-runs
commands on a copy, but does not keep or write them (capability
`approximate`): MCP Apps hosts that cannot show a viewer still get the
summary text, and a host without MCP Apps support keeps the session itself.
Without a native build, the WebAssembly build runs the same reducer in a
page; without network, everything works, because nothing in a session needs
it.

## Consequences

- Hosts compare one display revision instead of guessing from versions.
- An approval never moves to a layout it was not made on; the cost is that a
  person re-specifies targets after any layout change, even a harmless one.
- The log of applied commands grows with the session; hosts that keep long
  sessions should re-create them (`reopen`) from time to time, which starts a
  new log and keeps the history link.
