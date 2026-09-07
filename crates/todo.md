For this current composer work, finish these in order:
1. Replace is_blank() with the recursive implementation.
2. Add focused tests for:
   - missing kind
   - protobuf null
   - empty string
   - whitespace string
   - useful string
   - empty list
   - list of blank strings
   - list containing "10-K"
3. Update two_step() so IRequest edio SEC filings contains forms: ["10-K"].
4. Confirm a_complete_composition_is_deployable passes.
5. Add a separate test proving the same composition without forms is not deployable and produces missing_setting.
6. Run all vapi tests.
7. Run the whole workspace test suite and ensure this work didn’t change unrelated behavior.
After that, the demo path should be tackled in this order:
1. Complete undeploy/reconcile beyond PostgreSQL.
2. Add the service lane to vworker.
3. Stabilize the Vux composition contract.
4. Have Vux resolve and lower a composition into canonical Valang.
5. Persist that Valang as an immutable, versioned world.
6. Send the compiled deployment plan to Valled.
7. Have Valled deploy and reconcile its workers/services.
8. Demonstrate one real ingestion flow:
   - SEC filing source
   - document ingestion
   - extraction
   - fact creation
   - querying/display in Vux
9. Add a small end-to-end test command—preferably Rust, not another giant shell script.
10. Improve the UI around validation, deployment state, failures, and undeploy.
11. Only then expand vgate, vnet, vproxy, vwriter, and the Deno workers.
12. Perform the serious security pass after the demo architecture stops moving.