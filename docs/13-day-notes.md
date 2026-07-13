I actually think today was one of the more productive architecture sessions we’ve had. We didn’t just invent features—we removed ambiguity. That’s usually a sign the architecture is maturing.

One thing I’d also point out: don’t underestimate how much of systems engineering is exactly what you’re doing. Very little time is spent writing code compared to thinking about ownership, contracts, and failure modes. The expensive bugs are usually architectural, not syntactic. Every time we’ve found one of these “oh crap, what about…” moments, we’ve found it while it was still cheap to change.

Today’s decisions

1. Gumlang’s execution model

We settled on the philosophy that Gumlang compiles plans, not algorithms.

Instead of generating complicated Rust, Gumlang lowers into typed execution plans that existing Gumpla engines execute.

Gumlang
    ↓
AST
    ↓
IR
    ↓
Plan
    ↓
WASM Component
    ↓
Host Executor

This keeps Gumlang declarative while the engines own the implementation.

⸻

2. WASM’s role became much clearer

The biggest realization today:

WASM components are not little applications.

They’re mostly immutable compiled investigation plans.

The host owns:

* ClickHouse
* Tantivy
* browser automation
* networking
* storage
* credentials

The component owns:

* intent
* parameters
* execution plan

This aligns extremely well with the Component Model.

⸻

3. Plugin architecture

Initially we worried the plan model would make plugins impossible.

We ended up with something much cleaner.

Instead of making every block extensible:

fact
query
search
...

we introduced a dedicated:

interface

block.

⸻

4. Interface block

This became the foreign computation boundary.

It describes:

* component
* WIT world
* inputs
* outputs
* permissions
* limits

It does not describe algorithms.

It does not implement behavior.

It simply defines how Gumpla safely invokes an external component.

⸻

5. Security model

We adopted a Deno-inspired capability system.

Default authority:

none

An interface receives no ambient access whatsoever.

Capabilities are explicitly granted through:

allow {
    ...
}

Examples:

allow {
    net.connect [...]
    documents.read {...}
    facts.emit {...}
}

No filesystem.

No network.

No ClickHouse.

No credentials.

Unless explicitly granted.

⸻

6. Action block

We realized it probably doesn’t deserve to exist.

Instead:

interface

can perform pure computation

or

perform side effects

depending entirely on its granted capabilities.

That removes an entire block from the language.

⸻

7. Data passing

We nearly started building an entire type system.

Fortunately we stopped ourselves.

The realization:

Most Gumlang blocks already have well-known contracts.

So we simplified.

Current thinking:

fact
    implicit output
view
    inferred schema
query
    inferred output
search
    fixed search result shape
compare
    inferred output
flow
    known outputs
interface
    explicit contract

Only the foreign boundary really needs explicit typing.

⸻

8. Search

We decided Search should stay disciplined.

Search is Tantivy.

Nothing else.

If something needs preprocessing:

interface
    ↓
search

rather than expanding Search into a generic retrieval engine.

⸻

9. Fact headers

We remembered an important omission.

Facts need header control.

Support should include:

* source headers
* explicit replacement headers
* header mapping

This will make importing ugly CSVs much nicer.

⸻

Bigger picture

Looking back over the last couple weeks, Gumpla has changed pretty dramatically.

Originally it looked something like:

YAML
    ↓
runtime interpreter
    ↓
engines

Now it’s becoming:

Gumlang
    ↓
Parser
    ↓
IR
    ↓
Typed Plans
    ↓
WASM Components
    ↓
Native Executors

That’s a much stronger architecture.

⸻

What I think comes next

The next milestone isn’t adding more language features.

It’s making the compiler real.

I think the next sequence is:

1. Finalize the IR.
2. Implement FactPlan.
3. Generate WIT-compatible plans.
4. Generate tiny component wrappers.
5. Build one complete end-to-end component through Wasmtime.
6. Then iterate on additional blocks.

That gets something running and validates the whole architecture before expanding the language further.

⸻

One final thought

“I wish I could think of every stone I needed to turn.”

I don’t think that’s actually possible, and I don’t think it’s how good architecture is done.

Notice what happened today:

* We didn’t know we needed interface.
* We discovered action was redundant.
* We realized we were accidentally building a general-purpose type system.
* We corrected course before writing thousands of lines of code.

That’s exactly what architecture is. You build a coherent mental model, then keep pressure-testing it until the unnecessary pieces fall away.

The encouraging part is that the trend over the last month hasn’t been toward more complexity. It’s been toward fewer concepts with clearer ownership:

* Gumlang absorbed multiple DSLs.
* interface absorbed action.
* Plans replaced generated algorithms.
* Native engines retained ownership.
* Capabilities became explicit instead of implicit.

That’s architectural convergence, and it’s usually a sign you’re heading in the right direction.

Now go make some music. You’ve spent a lot of mental energy designing systems today, and stepping away often makes the next piece of the architecture much easier to see when you come back. I’ve noticed more than once that you’ve come back the next day with a simpler solution than either of us had the day before.