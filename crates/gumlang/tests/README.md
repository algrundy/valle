# Gumlang test strategy

The suite is arranged around compiler boundaries rather than individual helper
functions.

## 1. Parser fixtures

`parser_fixtures.rs` answers:

- Does Pest accept representative Gumlang?
- Are nested generic bodies retained losslessly enough for later block parsers?
- Do typed flow values become the expected AST variants?
- Do syntax errors report usable source spans?

These tests should change only when the **surface language** intentionally
changes.

## 2. Frontend validation

`frontend_validation.rs` answers:

- Are program-wide invariants enforced after parsing?
- Is lowering deterministic?
- Are registries canonical where order should not carry meaning?

These tests distinguish grammar validity from semantic validity. Pest can parse
two declarations with the same alias; the compiler frontend must reject them.

## 3. Component contract

`component_contract.rs` is the beginning of the WASM teaching layer. It asserts:

- one block becomes one component;
- component authority is derived, never requested by source text;
- typed plans are distinguished from opaque pending bodies;
- flow guests contain plans, not browser/network/filesystem handles.

A useful mental model is:

```text
Gumlang block
    -> typed component plan
    -> WASM guest imports a narrow WIT capability
    -> native host performs heavy or privileged work
```

The component is not a tiny container and is not given ambient operating-system
access. It is a deterministic plan plus narrow imported functions.

## Running

```bash
cargo test
```

To work test-first on `FactPlan`, add a new fixture and tests in a separate
`fact_plan.rs` file. Initially, the tests should describe the desired typed IR.
Then implement the dedicated fact-body parser and lowering until they pass.
Do not weaken `ComponentPlan::Pending` tests until a real `FactPlan` exists.
