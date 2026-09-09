# Step 8: Add the Kubernetes-originated status round trip

Worker self-reporting cannot describe a pod that never starts. Complete the
runtime-status design with a Kubernetes observer that publishes the same
runtime event contract from Kubernetes watch state.

## Global implementation rule

**keep file size as small as logically possible**

Keep Kubernetes watching, Kubernetes-to-domain translation, NATS publication,
and test fixtures in separate focused modules. Do not place a Kubernetes
controller inside `valled`'s main daemon module.

## Observer responsibility

Watch only Valle-managed workloads selected by labels such as:

```text
valle.dev/deployment-id
valle.dev/world-id
valle.dev/runner-id
valle.dev/plan-digest
```

Translate Kubernetes facts into the shared runtime envelope without exposing
raw Kubernetes objects as the domain contract.

At minimum handle:

- Pod created or container starting.
- Pod ready.
- Readiness lost.
- `ImagePullBackOff`.
- Unschedulable pod.
- Crash loop.
- OOM kill.
- Eviction.
- Pod deletion.

Use pod UID plus container restart/incarnation information for identity and
ordering. Never infer identity by parsing the pod name.

## Authority rules

- Kubernetes events may report platform availability.
- Worker events report application readiness and heartbeat.
- Define precedence when both sources report the same instance.
- A platform failure must not be erased by an older worker heartbeat.
- Plan digest and deployment desired state must still be validated by `valled`.

## k3s round-trip scenarios

### Healthy pod

Apply the rendered deployment, wait for pod readiness, observe the event in
NATS, and verify `valled` projects the runner healthy.

### Worker never starts

Use an invalid image. Verify Kubernetes-originated failure reaches NATS and
PostgreSQL even though `vworker` never publishes an event.

### Crash loop

Run a worker that exits after startup. Verify new incarnations do not collide
and the final projected status reflects the platform condition.

### Eviction or deletion

Delete the pod and verify the observer publishes the transition. If Kubernetes
creates a replacement, verify the runner becomes healthy under the replacement
identity.

## Test isolation

- Use a unique namespace per run when possible.
- Use unique NATS stream/consumer names or an isolated NATS instance.
- Apply only test-owned Kubernetes resources.
- Delete only the test namespace/resources during cleanup.

## Completion gate

- A pod that never starts is visible as failed without database or pod polling
  by `valled`.
- Kubernetes and worker events obey documented precedence and ordering.
- Replacement pods converge to healthy automatically.
- The observer can be deployed and restarted independently of `valled`.

