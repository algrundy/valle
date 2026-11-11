# Development script index

Run from the Valle root. These scripts are development tooling; choose one
controller mode for a workflow before running a launcher.

| Script | Purpose / status |
| --- | --- |
| [`run-valle.sh`](../run-valle.sh) | Start Vux, Wallace and a shared local catalog/fact API using the prepared k3s deployment. `--check` exercises both MCP reads and OpenClaw discovery. |
| `facts-dev.py`, `facts-proof.py` | Build/deploy the resident fact service, register definitions and run the fresh complaint-to-facts proof. Changes the existing development controller and adds a separate fact world. See [fact service](../docs/fact-service.md). |
| `bulk-reports.py` | Bounded manifest-driven PDF batches, recovery journal, verified text export. Uses an existing deployed world; no deployment or model invocation. See [bulk guide](../docs/bulk-reports.md). |
| `test_bulk_reports.py` | Offline provenance, recovery and tamper checks for the batch driver. |
| `k3s-control-dev.sh` | Maintained in-cluster Valled/Vroster deployment, status and complaint proof. `deploy` refuses active older host controller units. |
| `k3s-control-manifests.py` | Internal manifest renderer used by the control script. |
| `k3s-pipeline-proof.py` | Complaint-specific deployed proof, optionally interrupting Vroster. Not a generic batch importer. |
| `k3s-dev.sh`, `k3s-dev-infra.yaml` | Shared development infrastructure and earlier CSV smoke path; `run` starts a host controller. |
| `ch-robinson-dev.sh` | Earlier host-controller complaint setup, result export and Vux import. `setup`, `daemon`, `roster` start host controllers. |
| `local-investigation.sh` | Older all-in-one host-controller launcher. Do not use `up`/`servers` beside the cluster controllers for the same world. |
| `composer-dev.sh` | VGate/VAPI/Vux builder helper; check its host-controller assumptions before using `up`. |
| `mcp-smoke.py` | Real MCP catalog or stored-fact call against an existing VAPI. A successful handshake alone is not a backend proof. |
| `wallace-query-dev.py` | Prove or serve a local, read-only MCP/VAPI bridge to the existing deployed fact service. |
| `check-code-maps.py` | Offline navigation checks across sibling repositories. |
| `sensing-array-dev.py`, `test_sensing_array_dev.py` | Separate sensing development path with explicit live-stack opt-in and offline boundary tests. |
| `local-vworker-demo.sh` | Maintained older CSV worker demo. |
| `vux-builder.sh` | Earlier standalone builder demo. |
| `select_yzy_owners.py` | Investigation-specific cohort selection, outside the bulk document path. |
| `unit-of-work.json` | Older CSV example input; not a bulk report manifest. |

Keep `.local-k3s` and recovery journals private and outside version control.
They contain credentials or local evidence and checkpoints, not disposable docs.
