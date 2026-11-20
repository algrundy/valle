# Valle documentation

Use this index to choose a current entry point. A dated successful run is
evidence for that run; verify the present deployment before relying on it.

## Maintained entry points

| Need | Guide |
| --- | --- |
| Run the Texas pipeline and get a cited answer from Wallace | [Page search happy path](page-search-happy-path.md) |
| See what the investigation proved and where to resume | [Investigation checkpoint](investigation-happy-path.md) |
| Understand the pieces and try the Texas hypothesis in Vux | [Investigation walkthrough](../../vux/docs/investigation-workflow.md) |
| Bulk PDF ingestion, recovery and an explicit Wallace handoff | [Bulk reports](bulk-reports.md) |
| Deploy versioned fact definitions and the resident fact service | [Fact service](fact-service.md) |
| Find implemented capabilities and integration gaps | [Code map](code-map.md) |
| Operate the existing in-cluster document pipeline | [k3s pipeline](k3s-pipeline.md) |
| Bootstrap infrastructure / earlier CSV smoke path | [k3s development](k3s-development.md) |
| Understand deployment state and replacement | [Deployment lifecycle](deployment-lifecycle.md) |
| Read-only MCP discovery, stored assertion queries and local setup | [Wallace MCP](wallace-mcp.md) |
| Choose a script without mixing controller modes | [Script index](../scripts/README.md) |
| Maintain these guides | [Documentation maintenance](documenting-code.md) |

## Investigations to revisit

| Investigation | Material to keep |
| --- | --- |
| C.H. Robinson | [Source map](../CH-ROBINSON-SOURCE-MAP.md), [working checkpoint](../CH-ROBINSON-INVESTIGATION-TODO.md), and [complaint pipeline](../crates/valled/examples/ch-robinson/README.md) |
| YZY | [Investigation plan](../YZY-INVESTIGATION-TODO.md) and [cohort selection script](../scripts/select_yzy_owners.py) |

## Design references and backlogs

[Packs](packs-proposal.md), [two-lane extraction](../TWO_LANE_EXTRACTION.md),
[acquisition and security](../todo.md), [VAPI](vapi-todo.md), and
[Vux review](vux-review-todo.md) record design decisions and earlier
findings. Check the current implementation before picking up an item.

## Deployment references and unfinished runtime work

The [Docker runbook](deployment-runbook.md),
[Vux deployment guide](vux-deployment.md) and [round-trip plans](valled-round-trip/README.md)
include older operating modes and runtime acceptance requirements. The
Vux deployment guide describes an earlier host-controller setup. For the
prepared in-cluster stack, use [the Valle launcher](../run-valle.sh) and the
[k3s pipeline guide](k3s-pipeline.md).

## Keeping the working tree useful

Keep a document when it explains current behavior, records an important
architectural decision, or tracks concrete unfinished work. Give each subject
one maintained home and link to it from this index or the code map.

Delete superseded drafts, copied conversations, completed short-term plans and
unused command scratchpads. Committed originals remain in Git history; no
archive directory is needed. Before deleting, check references, move any unique
current requirements into the maintained guide, and repair remaining links in
the same change. Keep source evidence and execution records under their own
retention rules.
