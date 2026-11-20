# Development script index

Run from the Valle root. Use `./run-valle.sh` to open Vux on the prepared
cluster. Use the other scripts for their specific setup, investigation, or
verification tasks.

## Current operator paths

| Script | Purpose |
| --- | --- |
| [`run-valle.sh`](../run-valle.sh) | Start Vux, Wallace and a shared local catalog/fact API using the prepared k3s deployment. `--check` exercises both MCP reads and OpenClaw discovery. |
| `bulk-reports.py` | Bounded manifest-driven PDF batches, recovery journal, verified text export. Uses an existing deployed world; no deployment or model invocation. See [bulk guide](../docs/bulk-reports.md). |
| `wallace-query-dev.py` | Prove or serve a local, read-only MCP/VAPI bridge to the existing deployed fact service. |
| `mcp-smoke.py` | Real MCP catalog or stored-fact call against an existing VAPI. A successful handshake alone is not a backend proof. |
| `texas-archive-dev.py` | Set up the Texas archive and proxy for the Vux template. See the [page search workflow](../docs/page-search-happy-path.md). |
| `facts-dev.py`, `facts-proof.py` | Build/deploy the resident fact service, register definitions and run the fresh complaint-to-facts proof. Changes the existing development controller and adds a separate fact world. See [fact service](../docs/fact-service.md). |
| `k3s-control-dev.sh` | In-cluster control plane, status, and complaint proof. Its deploy command applies the bootstrap manifest. For an existing configured cluster, follow the [targeted rollout procedure](../docs/page-search-happy-path.md#storage-and-scope). |
| `k3s-dev.sh`, `k3s-dev-infra.yaml` | Shared development infrastructure and earlier CSV smoke path; `run` starts a host controller. |

## Investigation and regression proofs

| Script | Purpose |
| --- | --- |
| `ch-robinson-dev.sh` | Earlier host-controller complaint setup, result export and Vux import. `setup`, `daemon`, `roster` start host controllers. |
| `k3s-pipeline-proof.py` | Complaint-specific deployed proof, optionally interrupting Vroster. Not a generic batch importer. |
| `select_yzy_owners.py` | Investigation-specific cohort selection, outside the bulk document path. |
| `texas-filing-dev.py` | Earlier Texas filing and rule proof. The archived Vux pipeline is the current operator path. |
| `pdf-acquisition-dev.py` | Deployed acquisition-to-fact regression for the Federal Register PDF. |
| `sensing-array-dev.py`, `test_sensing_array_dev.py` | Separate sensing development path with explicit live-stack opt-in and offline boundary tests. |
| `local-vworker-demo.sh` | Maintained older CSV worker demo. |
| `unit-of-work.json` | Older CSV example input; not a bulk report manifest. |
| `test_bulk_reports.py` | Offline provenance, recovery and tamper checks for the batch driver. |
| `check-code-maps.py` | Offline navigation checks across sibling repositories. |

## Setup helpers and older launchers

| Script | Purpose |
| --- | --- |
| `k3s-control-manifests.py` | Internal manifest renderer used by the control script. |
| `router-dev.py` | Enables per-deployment workflow routers on the prepared development cluster. |
| `k3s-runner-egress-policy.yaml` | Kubernetes egress policy for acquisition runners. Review the namespace and selected workloads before applying. |
| `composer-dev.sh` | VGate/VAPI/Vux builder helper; check its host-controller assumptions before using `up`. |
| `local-investigation.sh` | Older all-in-one host-controller launcher. Do not use `up`/`servers` beside the cluster controllers for the same world. |

Keep `.local-k3s` and recovery journals private and outside version control.
They contain credentials or local evidence and checkpoints.
