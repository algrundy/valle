#!/usr/bin/env python3
"""Prove the deployed C.H. Robinson service pipeline, including offline-router recovery."""
import argparse
import base64
from datetime import datetime, timezone
import json
from pathlib import Path
import subprocess
import time
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-root", required=True, type=Path)
    parser.add_argument("--namespace", required=True)
    parser.add_argument("--world", default="ch-robinson-complaint")
    parser.add_argument("--restart-router", action="store_true")
    parser.add_argument("--timeout", type=int, default=180)
    args = parser.parse_args()
    if args.world != "ch-robinson-complaint":
        parser.error("this proof checks the C.H. Robinson fixture; deploy can target other pinned workflows")
    run_id = "k3s-proof-" + datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8]
    directory = args.state_root / "control" / "proofs" / run_id
    directory.mkdir(parents=True, mode=0o700)
    roster = "valle-vroster-" + args.world
    controller = "deployment/valle-valled"
    pod_directory = "/tmp/" + run_id
    paused = False

    def kc(*command, data=None, check=True):
        process = subprocess.run(["kubectl", "--namespace", args.namespace, "--request-timeout=20s", *command],
                                 input=data, text=True, capture_output=True, timeout=max(args.timeout, 45))
        if check and process.returncode:
            raise RuntimeError(f"kubectl {command[0]} failed: {process.stderr.strip()}")
        return process

    def execute(target, *command, data=None, check=True):
        return kc("exec", *( ["-i"] if data is not None else []), target, "--", *command, data=data, check=check)

    def save(name, value):
        (directory / name).write_text(json.dumps(value, indent=2) + "\n")
        return value

    def put(name, value):
        path = f"{pod_directory}/{name}"
        execute(controller, "sh", "-c", 'cat > "$1"', "sh", path, data=json.dumps(value))
        return path

    def nats(*command, data=None, check=True):
        return execute(controller, "nats", "--no-context", "--server", f"nats://nats.{args.namespace}.svc.cluster.local:4222",
                       *command, data=data, check=check)

    def last_result(subject):
        response = nats("stream", "get", "VALLE_COMMANDS", "--last-for", subject, "--json", check=False)
        if response.returncode:
            return None
        message = json.loads(response.stdout)
        if "job_id" in message:
            return message
        body = message.get("message", message).get("data")
        if isinstance(body, dict):
            return body
        try:
            return json.loads(base64.b64decode(body))
        except (ValueError, TypeError):
            return json.loads(body)

    def wait_until(action, description):
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            value = action()
            if value:
                return value
            time.sleep(2)
        raise RuntimeError("timed out waiting for " + description)

    def restore():
        nonlocal paused
        kc("scale", "deployment/" + roster, "--replicas=1")
        paused = False
        kc("rollout", "status", "deployment/" + roster, "--timeout=180s")

    def counts():
        # run_id is generated internally, not supplied as SQL text by the caller.
        query = f"""SELECT json_build_object(
            'receipts', (SELECT count(*) FROM vroster_workflow_receipts WHERE result->>'execution_id' = '{run_id}'),
            'dispatches', (SELECT count(*) FROM vroster_workflow_outbox WHERE envelope->'job'->'execution'->>'execution_id' = '{run_id}'),
            'unpublished', (SELECT count(*) FROM vroster_workflow_outbox WHERE envelope->'job'->'execution'->>'execution_id' = '{run_id}' AND published_at IS NULL),
            'outputs', (SELECT count(*) FROM vroster_output_catalog WHERE execution_id = '{run_id}'))"""
        return json.loads(execute("postgres-0", "psql", "-U", "valle", "-d", "vroster", "-tAc", query).stdout)

    try:
        kc("rollout", "status", controller, "--timeout=180s")
        kc("rollout", "status", "deployment/" + roster, "--timeout=180s")
        plan = save("workflow-plan.json", json.loads(execute(controller, "valled", "workflow-plan", "--world-id", args.world).stdout))
        deployed_plan = json.loads(execute("deployment/" + roster, "cat", "/etc/valle/workflow-plan.json").stdout)
        assert plan == deployed_plan, "Vroster must run the exact active pinned workflow"
        original = args.state_root / "ch-robinson" / "runs" / "chr-exec-20261009T222033Z" / "ingress.json"
        ingress = json.loads(original.read_text())
        source = ingress["typed_object_ref"]
        execute(controller, "mkdir", "-p", pod_directory)
        ref_file = put("input.ref.json", source)
        verified = json.loads(execute(controller, "valled", "dev-ingress", "verify", "--reference", ref_file).stdout)
        assert verified["verified"] and verified["sha256"] == "bafa91f91c16614dbf22f431f4e7c7617b334ac9205db7bfec526fda3e035f4e"
        save("input.verify.json", verified)
        work = {"world_id": args.world, "system_id": "vextract", "execution_id": run_id,
                "trace_id": run_id, "idempotency_key": run_id, "inputs": [source]}
        save("work.json", work)
        work_file = put("work.json", work)
        if args.restart_router:
            # A completed extraction must stay in JetStream while the router is offline.
            paused = True
            kc("scale", "deployment/" + roster, "--replicas=0")
            kc("wait", "--for=delete", "pod", "--selector=app.kubernetes.io/name=" + roster, "--timeout=60s")
        schedule = save("schedule.json", json.loads(execute(controller, "valled", "schedule", "--file", work_file).stdout))
        token = plan["deployment_id"].replace("-", "")
        extract_subject = f"valle.deployments.{token}.runners.vextract.commands"
        result = wait_until(lambda: (lambda r: r if r and r.get("job_id") == schedule["job_id"] else None)(last_result(extract_subject)),
                            "Vextract's durable result")
        save("extraction.result.json", result)
        if paused:
            assert counts() == {"receipts": 0, "dispatches": 0, "unpublished": 0, "outputs": 0}, "router was not offline"
            restore()

        def outputs():
            found = {}
            for contract in ("document-text-v1", "prose-observations-v1"):
                rows = json.loads(execute("deployment/" + roster, "vroster", "--config", "/etc/valle/vroster.json",
                                         "lookup-outputs", "--contract", contract, "--limit", "1000").stdout)
                rows = [row for row in rows if row["execution_id"] == run_id]
                if not rows:
                    return None
                assert len(rows) == 1, "duplicate catalog output"
                found[contract] = rows[0]
            return found
        catalog = save("catalog.json", wait_until(outputs, "both automatic pipeline outputs"))
        bodies = {}
        for contract, record in catalog.items():
            assert record["trace_id"] == run_id and record["deployment_id"] == plan["deployment_id"]
            reference = put(contract + ".ref.json", record["object"])
            destination = f"{pod_directory}/{contract}.json"
            verify = json.loads(execute(controller, "valled", "dev-ingress", "verify", "--reference", reference, "--save", destination).stdout)
            assert verify["verified"]
            save(contract + ".verify.json", verify)
            bodies[contract] = json.loads(execute(controller, "cat", destination).stdout)
        text = bodies["document-text-v1"]
        prose = bodies["prose-observations-v1"]
        assert text["source"]["sha256"] == verified["sha256"] and text["extraction"]["page_count"] == 66
        assert len(text["pages"]) == 66
        assert {"4005857", "3487141"}.issubset({m["value"] for m in prose["mentions"] if m["type"] == "USDOT"})
        # Repeat the initial submission, then replay the extraction result without broker dedup.
        replay = save("schedule-replay.json", json.loads(execute(controller, "valled", "schedule", "--file", work_file).stdout))
        assert replay["job_id"] == schedule["job_id"], "initial job idempotency failed"
        nats("publish", extract_subject, "--jetstream", "--force-stdin", "--no-templates", data=json.dumps(result))
        latest = json.loads(nats("stream", "get", "VALLE_COMMANDS", "--last-for", extract_subject, "--json").stdout)
        replay_sequence = latest["seq"]
        consumer = f"vroster-{token}-vextract"
        def replay_consumed():
            info = json.loads(nats("consumer", "info", "VALLE_COMMANDS", consumer, "--json").stdout)
            return info if info["ack_floor"]["stream_seq"] >= replay_sequence else None
        save("replay-consumer.json", wait_until(replay_consumed, "acknowledged duplicate result"))
        final_counts = save("counts.json", counts())
        assert final_counts == {"receipts": 2, "dispatches": 1, "unpublished": 0, "outputs": 2}, final_counts
        report = {"passed": True, "execution_id": run_id, "trace_id": run_id,
                  "deployment_id": plan["deployment_id"], "initial_job_id": schedule["job_id"],
                  "router_offline_recovery": args.restart_router, "page_count": 66,
                  "verified_outputs": {key: value["object"] for key, value in catalog.items()},
                  "counts": final_counts, "proof_directory": str(directory)}
        save("proof.json", report)
        print(json.dumps(report, indent=2))
    except Exception as error:
        save("failure.json", {"passed": False, "error": str(error)})
        for name, target in (("valled", controller), ("vroster", "deployment/" + roster)):
            response = kc("logs", target, "--all-containers", "--tail=100", check=False)
            (directory / (name + ".log")).write_text(response.stdout + response.stderr)
        raise
    finally:
        if paused:
            restore()
        execute(controller, "rm", "-rf", pod_directory, check=False)


if __name__ == "__main__":
    main()
