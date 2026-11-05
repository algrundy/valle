# Keeping code understandable

The [functionality map](code-map.md) is the starting point for humans and model
assistants. Keep documentation close to the implementation that owns it. Older
roadmaps and conversation notes can explain intent; the current source and
relevant checks establish behavior.

## Document a capability

Use one row in the owning repository's code map for a small capability. Give a
larger capability its own document, linked from that row. Cover:

1. The user or operator action and observable result.
2. The boundary: CLI, API, job contract or function that accepts the input.
3. The owning implementation and the next significant calls, with relative
   file links and exact symbol names.
4. Authority and side effects: what is validated, which resources may be used,
   and when durable writes or external work happen.
5. Failure/retry/cancellation behavior, where relevant.
6. Tests or a reproducible proof, including external prerequisites.
7. Status: implemented path, fixture, incomplete integration or proposal.

Do not use test counts, model names, pod health or one workstation's paths as
permanent architectural facts. Record dated runs in their proof artifacts.
Keep credentials and actual resource files out of examples and documentation.

## Comments in source

Use module documentation to explain ownership and the route through a module.
Use function documentation for public contracts. Put short comments beside
ordering constraints, authority decisions and failure recovery that a reader
could otherwise accidentally break. Examples include committing a receipt
before returning success, or publishing a result before acknowledging input.

Avoid narrating obvious assignments and loops, duplicating whole manuals in
comments, or adding a second label to every function. Generated files should
be changed through their canonical schema/generator rather than annotated by
hand. Refactoring names and boundaries can be considered separately from a
documentation-only change.

## A reading path for a fresh session

1. Read the repository README and code map, then follow the requested flow.
2. Inspect repository instructions and working-tree changes before editing.
3. Read the actual input/output types, implementation and relevant tests.
4. Separate planned behavior from current behavior; distinguish a unit fixture
   from a deployed proof and live-model evaluation.
5. Update the code map or capability document in the same change when an entry
   point, contract, ownership boundary or integration status changes.
6. Run `python3 scripts/check-code-maps.py` from Valle after navigation edits.
   It checks local links and a small set of named code entry points, not prose
   accuracy or runtime behavior. Missing sibling checkouts are reported as
   skipped; use `--require-siblings` in the complete workspace.

Merge a documented, verified vertical slice when it stands on its own. Keep
the next capability's implementation and assumptions in its own change.

## Retire documentation

Keep documents that describe current behavior, important decisions or concrete
unfinished work. Use one maintained home per subject. Delete superseded drafts,
copied conversations and unused command scratchpads after checking references
and moving any unique current requirements to that maintained home. Git history
retains committed originals; do not add an archive tree for obsolete files.
Update indexes and links in the same change. Source evidence and execution
records have separate retention requirements.
