# Step 7: Test runtime resilience and terminal state

After the happy Docker round trip passes, prove that the status plane remains
correct during restart, silence, transport failure, daemon restart, and
undeploy.

## Global implementation rule

**keep file size as small as logically possible**

Use separate scenarios for separate failures. Share only infrastructure and
bounded condition helpers.

## Worker restart

1. Deploy and wait for projected `Ready`.
2. Record the current incarnation and sequence.
3. Restart the same Docker container or worker process.
4. Require a new incarnation beginning at sequence 1.
5. Verify it is not classified as duplicate or stale.
6. Verify old-incarnation messages cannot overwrite the new state.
7. Verify the runner returns to healthy without reconciliation.

## Silent death

1. Use a short test heartbeat timeout.
2. Disable automatic restart for the test container.
3. Kill or pause it so it cannot publish `Stopped`.
4. Do not call reconciliation.
5. Wait for deadline expiration.
6. Verify observation, runner, and deployment become unavailable/failed.
7. Verify the error identifies heartbeat expiration.

## Deadline races and failure

- Refresh immediately before an old deadline fires; the old deadline must be
  harmless.
- Make the first expiration database write fail; verify it retries and
  eventually succeeds.
- Replay a delayed old heartbeat; it must not create a fresh full timeout from
  arrival time if it was already stale when emitted.

## Valled restart and hydration

1. Project a healthy worker.
2. Stop the runtime consumer/deadline owner.
3. Allow the observation to age beyond its timeout.
4. Start a new owner and hydrate once from PostgreSQL.
5. Verify it expires the stale observation promptly.
6. Verify no periodic database scan is introduced.

## Consumer failure supervision

Force the runtime consumer task to return unexpectedly. Verify the daemon
either restarts it with bounded backoff or terminates with an error visible to
the process supervisor. The daemon must not continue silently without runtime
status ingestion.

## Undeploy terminality

1. Deploy and become healthy.
2. Request undeploy and perform direct actuator cleanup.
3. Verify the deployment and runners are stopped.
4. Deliver late heartbeat, failure, and stopped events.
5. Allow old in-memory deadlines to fire.
6. Restart `valled` and hydrate deadlines.
7. Verify the deployment remains stopped throughout.

## Completion gate

- Restart, silence, and daemon restart converge without manual reconciliation.
- A transient expiration failure cannot leave permanent false health.
- Undeploy is a terminal state against messages and timers.
- All scenarios have bounded cleanup even when assertions fail.

