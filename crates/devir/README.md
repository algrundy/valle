# devir

`devir` is a development-only TUI for drafting Vact component declarations,
drafting minimal Virlang subsystems, validating them with the real Virlang
compiler, and creating immutable local deployment snapshots.

It is not included in Virgil runtime images, does not operate containers, and
does not expose a shell or container command surface. The publication backend
is local/in-memory in this scaffold; connecting authenticated virgild APIs is a
later step.

Run beside the `virlang` crate:

```sh
cargo run
```

Keys:

- `1`, `2`, `3`: components, subsystems, deployments
- `n`: new draft
- `e` or Enter: edit
- Tab/Shift-Tab: move through editor fields
- Ctrl-S: save and validate
- `d`: compile and deploy selected subsystem locally
- `j`/`k` or arrow keys: navigate
- `q`: quit

Drafts intentionally live in memory. Files remain test fixtures and optional
exports; server-side draft storage can be added with the authenticated backend.
