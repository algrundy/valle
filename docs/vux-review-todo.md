# Vux review TODO

These are the two remaining correctness findings from the September 11 builder
review. The server-side cycle diagnostic was fixed during that review.
Vux now lives in the sibling `../vux` repository.

## Mask every sensitive setting

`../vux/src/lib/builder/SettingFields.svelte` currently chooses controls by setting
kind before checking `field.sensitive`. As a result, a sensitive number, choice,
toggle, or text-list is displayed by its ordinary unmasked control.

Choose and document one invariant:

- Preferably, render `field.sensitive` through an appropriate concealed editor
  before branching on ordinary setting kinds.
- Alternatively, if only text secrets are intentionally supported, reject
  `sensitive = true` for every other `ConfigurationKind` when signed component
  metadata is validated.

Acceptance criteria:

- No value marked sensitive is visible by default.
- Reveal is an explicit local action and returns to concealed state.
- Sensitive values never appear in notices, diagnostics, logs, or telemetry.
- Tests cover every allowed sensitive setting kind.

## Scope asynchronous builder responses to the open space

`../vux/src/lib/builder/BuilderWorkspace.svelte` rejects stale plan and commit
responses using only `compositionId`. That is insufficient for the fact builder,
because every space uses the composition id `facts`. A request begun in one
space can therefore finish after navigation and update the UI for another.

Capture the complete request identity (`spaceId` and `compositionId`) or a
monotonically increasing operation generation before planning, committing, and
polling. Apply a response only when that identity still matches the open
workspace.

Acceptance criteria:

- A plan started in space A cannot replace the plan or notice in space B.
- A deployment receipt from space A cannot start polling or display a
  submission in space B.
- Status polling stops when either the space or composition changes.
- Tests exercise navigation between two `/facts/[space]` routes while plan and
  commit requests are unresolved.
