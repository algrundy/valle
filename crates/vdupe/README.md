# vdupe

VDupe is the intended owner of feedback-loop deduplication and the durable
outbox for follow-up work. It is **scaffold only** today: the library defines
the key and per-chain hop policy, while the binary exits with an explicit
not-wired error. Feedback links in the composer still cannot be deployed.

The eventual flow is: consume a durable result, resolve feedback edges from
the activated graph, assemble the target's complete input state, and submit a
batch of candidates to PostgreSQL. In one transaction, insert each key with
`ON CONFLICT DO NOTHING`; for inserted keys only, create the target job and
outbox row. Acknowledge the source result only after commit. An outbox relay
then publishes work, tolerating retries and duplicate delivery. Postgres is
the authority; a process-local cache or Redis Bloom filter is not required
for correctness.

The dedupe key is scoped by deployment, immutable plan digest, root causal
chain, target binding, and canonical target input-state digest. A distinct
root event gets a fresh chain ID even if a pipeline has been running for
months. The hop limit is only a safety brake on that chain; normal completion
is no new state, no output, or an explicit application-level stop. It is not
a timeout or total-iteration limit for the deployment.

Before enabling this service, the integration needs to settle and implement:

- A trusted result router/plan contract that identifies feedback edges and
  target input ports. A component-supplied destination flag must not override
  the deployed graph.
- A durable way to recover chain ID and hop for each result: either extend
  work/result metadata or correlate the existing result `job_id` with a
  committed job record. The current envelopes do not carry both directly.
- Canonical target-input hashing, including ports, contracts, scope, and the
  intended equivalence of object references. Hashing one result object is
  insufficient for a multi-input target.
- The PostgreSQL batch schema, partitioning key, transactional dedupe + job
  + outbox write, replay/ack behavior, and retention. Any unique constraint
  on a partitioned table must include its partition key.
- Deployment-level `max_hops` validation and observability for duplicates,
  stopped chains, queue lag, and poison messages.

The worker can keep publishing results as it does now. VDupe should derive
where a result goes from the activated graph rather than asking each worker
or component to address VDupe directly.
