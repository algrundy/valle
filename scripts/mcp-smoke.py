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
    parser.add_argument("--limit", type=int, default=5)
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    env = {**os.environ, "VALLE_MCP_SPACE_ID": args.space, "VALLE_MCP_VAPI_URL": args.vapi_url}
    process = subprocess.Popen([str(args.binary.resolve())], env=env, text=True,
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
        if names != ["valle_list_capabilities"]:
            raise RuntimeError("Unexpected MCP tool surface: " + repr(names))
        result = request(3, "tools/call", {"name": "valle_list_capabilities",
                         "arguments": {"query": args.query, "limit": args.limit}})
        report = {"server": initialized["serverInfo"], "tools": names, "result": result}
        if args.report:
            args.report.parent.mkdir(parents=True, exist_ok=True)
            args.report.write_text(json.dumps(report, indent=2) + "\n")
        data = result.get("structuredContent", {})
        if result.get("isError"):
            print("MCP connected; VAPI read failed: " + json.dumps(data.get("error", {})), file=sys.stderr)
            return 1
        print(f"MCP catalog read succeeded: {len(data['capabilities'])} returned, "
              f"{data['matched_count']} matched; digest {data['catalog_digest']}")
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
