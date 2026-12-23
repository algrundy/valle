
abandoned. was building an intel pipeline but realized the center of gravity was wrong. this was the core. used some of it.


Built it user focused then I got really interested in AI while building this. This was a platform with an agent when I was more interested in an agent who has a platform.




# Valle

Valle compiles world descriptions, deploys pinned workers and native services,
and executes typed jobs with durable output references. It owns shared
contracts, the control plane, worker runtime and workflow routing.

Start with [the Texas investigation in Vux and Wallace](docs/page-search-happy-path.md)
or [bulk report ingestion](docs/bulk-reports.md). Use [the documentation index](docs/README.md)
to find other workflows and the [functionality and code map](docs/code-map.md) to find the code. It connects the
main user/operator actions to source, contracts, tests and current integration
limits across Valle, Sact, Vact, Valagent and Vux. Use the
[documentation maintenance guide](docs/documenting-code.md) when extending it.

## Main entry points

- [Core](crates/core/src/lib.rs): shared references, jobs, plans and protocols.
- [Valang](crates/valang/src/lib.rs): source compilation and validation.
- [Valled](crates/valled/src/lib.rs): admission, planning, deployment and scheduling.
- [Vworker](crates/vworker/src/lib.rs): authorized native and Wasm execution.
- [Vroster](crates/vroster/README.md): durable output routing and cataloguing.
- [Fact definitions and service](docs/fact-service.md): pinned declarative mappings, durable assertions and bounded queries.
- [Wallace MCP adapter](docs/wallace-mcp.md): read-only catalog discovery and fact queries.
- [Vsearch](crates/vsearch/src/lib.rs): opt-in full-text indexing and page citations through [VAPI](docs/page-search-happy-path.md).
- [VAPI](crates/vapi/src/server.rs): UI-facing composition, document and query APIs.
- [VGate](crates/vgate/README.md): signed component release admission.

## Run and verify a deployment

On the prepared local k3s development stack, launch Vux, Wallace, VGate and VAPI
with `./run-valle.sh`. Use `./run-valle.sh --check` to verify the live catalog,
fact query and OpenClaw tool discovery without opening Vux. Both modes register
the two read-only tools in the local OpenClaw profile.

The launcher uses the existing `pdf-acquisition` deployment and fact service.
The launcher reuses running VAPI and VGate units. Closing Vux stops only the
VAPI and VGate units this invocation started. The cluster and Wallace services
remain available. See [desktop launcher setup](docs/wallace-mcp.md#start-valle-vux-and-wallace-together).

Follow [k3s development](docs/k3s-development.md) for infrastructure and the initial
worker deployment. Use [the deployed pipeline guide](docs/k3s-pipeline.md) for
routed work, recovery checks and operational procedures. The older
[Docker runbook](docs/deployment-runbook.md) is historical. A healthy process
and a completed job are separate milestones.

For navigation checks run `python3 scripts/check-code-maps.py`. Runtime and
integration check entry points, with their limits, are listed in the code map.

## Development tools

Use the [script index](scripts/README.md) to choose a launcher.
The in-cluster control plane and older host-controller launchers are separate
operating modes. Check current controller placement before starting a launcher.
