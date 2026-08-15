The production Kubernetes template supplies these values from its plan and
runtime secrets. For a local process, configure the same environment and run:

```bash
vworker run \
  --plan-store primary \
  --plan-bucket virgil-plans \
  --plan-key deployments/csv-transform/1.json
```

The local-only container probe is:

```bash
vworker health
```
