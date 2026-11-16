#!/usr/bin/env python3
"""Bounded stdio MCP proof against an existing VAPI; no model or MCP Python SDK."""
import argparse
import json
import os
from pathlib import Path
from queue import Queue, Empty
import subprocess
import sys
from threading import Thread


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path(__file__).resolve().parents[1] / "target/debug/valle-mcp")
    parser.add_argument("--space", required=True)
    parser.add_argument("--vapi-url", default="http://127.0.0.1:50051")
    parser.add_argument("--query", default="")
    parser.add_argument("--tool", choices=["capabilities", "facts"], default="capabilities")
    parser.add_argument("--local-facts", action="store_true", help="launch the existing-deployment fact bridge automatically")
    parser.add_argument("--print-result", action="store_true")
    parser.add_argument("--require-tools", default="", help="comma-separated tool names valle-mcp must advertise")
    parser.add_argument("--subject")
    parser.add_argument("--predicate")
    parser.add_argument("--object")
    parser.add_argument("--after")
    parser.add_argument("--limit", type=int, default=5)
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    env = {**os.environ, "VALLE_MCP_SPACE_ID": args.space, "VALLE_MCP_VAPI_URL": args.vapi_url}
    command = ([sys.executable, str(Path(__file__).resolve().parent / "wallace-query-dev.py"), "mcp"]
               if args.local_facts else [str(args.binary.resolve())])
    if args.local_facts and (args.tool != "facts" or args.space != "facts-lab"):
        parser.error("--local-facts requires --tool facts --space facts-lab")
    process = subprocess.Popen(command, env=env, text=True,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    responses = Queue()

    def read_stdout():
        try:
            while True:
                line = process.stdout.readline(256 * 1024)
                if not line:
                    responses.put(RuntimeError("MCP server closed stdout; check its configuration"))
                    return
                if not line.endswith("\n"):
                    raise RuntimeError("MCP response exceeds the proof reader's size limit")
                responses.put(json.loads(line))
        except Exception as error:
            responses.put(error)

    Thread(target=read_stdout, daemon=True).start()

    def write(value):
        process.stdin.write(json.dumps(value) + "\n")
        process.stdin.flush()

    def request(identifier, method, params):
        write({"jsonrpc": "2.0", "id": identifier, "method": method, "params": params})
        while True:
            try:
                response = responses.get(timeout=10)
            except Empty:
                raise RuntimeError("MCP response timed out") from None
            if isinstance(response, Exception):
                raise response
            if response.get("id") == identifier:
                if "error" in response:
                    raise RuntimeError("MCP protocol request failed: " + json.dumps(response["error"]))
                return response["result"]

    try:
        initialized = request(1, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                              "clientInfo": {"name": "valle-mcp-smoke", "version": "1"}})
        write({"jsonrpc": "2.0", "method": "notifications/initialized"})
        tools = request(2, "tools/list", {})["tools"]
        names = [tool["name"] for tool in tools]
        tool = "valle_query_facts" if args.tool == "facts" else "valle_list_capabilities"
        if tool not in names:
            raise RuntimeError(f"MCP did not advertise {tool}; discovered tools: {names!r}")
        missing = sorted(set(filter(None, args.require_tools.split(","))) - set(names))
        if missing:
            raise RuntimeError(f"valle-mcp does not expose tools the Vux allowlist names: {missing!r}")
        arguments = ({"subject": args.subject, "predicate": args.predicate, "object": args.object, "after": args.after,
                      "limit": args.limit} if args.tool == "facts" else {"query": args.query, "limit": args.limit})
        result = request(3, "tools/call", {"name": tool, "arguments": arguments})
        report = {"server": initialized["serverInfo"], "tools": names, "result": result}
        if args.report:
            args.report.parent.mkdir(parents=True, exist_ok=True)
            args.report.write_text(json.dumps(report, indent=2) + "\n")
        data = result.get("structuredContent", {})
        if result.get("isError"):
            print("MCP connected; VAPI read failed: " + json.dumps(data.get("error", {})), file=sys.stderr)
            return 1
        if args.tool == "facts":
            print(f"MCP stored-fact read succeeded: {len(data['facts'])} assertions; "
                  f"more pages: {data['next_after'] is not None}")
        else:
            print(f"MCP catalog read succeeded: {len(data['capabilities'])} returned, "
                  f"{data['matched_count']} matched; digest {data['catalog_digest']}")
        if args.print_result:
            print(json.dumps(data, indent=2))
        return 0
    finally:
        if process.stdin:
            process.stdin.close()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.terminate()
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        process.stdout.close()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
