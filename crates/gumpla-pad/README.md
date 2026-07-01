# gumpla-pad

Runtime worker for Gumpla fact composition.

This crate now owns the collapsed structured CSV-export path that previously
lived under `gumpla_core/src/source/structured`, plus a thin gumlang execution
surface.

Current split:

- `gumlang`: parse `.gum`, compile inspectable instruction plans, expose runtime execution hooks.
- `gumpla-pad`: resolve sources, run gumlang plans, emit canonical CSV, send a handoff message to `gumpla-chwrite`.
- `gumpla-chwrite`: load emitted canonical CSV into ClickHouse.

No scheduler is introduced here. The intended path is channel-driven:

```text
gumpla-capture -> CaptureToPad -> gumpla-pad -> PadToChwrite -> gumpla-chwrite
```

Source metadata such as bucket/object key/delimiter lives outside `.gum` in a
registry record. `.gum` stays focused on fact composition.
