#!/usr/bin/env python3
"""Local read-only fact-query profile backed by the existing deployed fact service.

`prove` exercises the actual stdio MCP binary against VAPI and the live ledger.
`serve` keeps the operator-scoped VAPI bridge available for a local MCP client.
`mcp` starts that bridge and the MCP server together, keeping stdout protocol-only.
No cluster deployment changes, model inference, database writes, or global agent
configuration changes. Credentials stay in a private temporary file.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[1]
NAMESPACE = os.environ.get('VALLE_K3S_DEV_NAMESPACE', 'valle-dev')
STATE = Path(os.environ.get('VALLE_K3S_DEV_STATE_DIR', ROOT / '.local-k3s')) / 'wallace-query'
SOURCE_SUBJECT = 'document:sha256:ce637bb4f249b47e0726e8e8a11808231a2ea7336120732d2b39a651bbd60885'


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def run(command):
    result = subprocess.run(command, capture_output=True, timeout=20)
    if result.returncode:
        raise RuntimeError(f'{command[0]} {command[1]} failed; no credentials were printed')
    return result.stdout


def wait_port(port, process):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError('Local query process exited; inspect the private startup log')
        try:
            with socket.create_connection(('127.0.0.1', port), timeout=.2):
                return
        except OSError:
            time.sleep(.2)
    raise RuntimeError('Local query process did not become ready')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['prove', 'serve', 'mcp'])
    parser.add_argument('--full-vapi', action='store_true',
                        help='serve the fact bridge alongside the configured VAPI services')
    args = parser.parse_args()
    if args.full_vapi and args.command != 'serve':
        parser.error('--full-vapi requires serve')
    os.umask(0o077)
    STATE.mkdir(parents=True, exist_ok=True)
    for name in ['vapi', 'valle-mcp']:
        if not (ROOT / 'target/debug' / name).is_file():
            raise RuntimeError('Build vapi and valle-mcp first; see docs/wallace-mcp.md')
    # Prefer the upgraded standalone reader when its installation has a
    # receipt. It reads the same facts-lab namespace as the PDF fact runner.
    kc = ['kubectl', '--namespace', NAMESPACE, '--request-timeout=10s']
    query_receipt = STATE.parent / 'facts/query-submission.json'
    if query_receipt.is_file():
        submission = json.loads(query_receipt.read_text())
        status = json.loads(run([*kc, 'exec', 'deployment/valle-valled', '--', 'valled',
                                 'status', '--submission-id', submission['submission_id']]))
        deployment = next(d['deployment_id'] for d in status['deployments']
                          if d['system_id'] == 'document-facts' and d['status'] == 'healthy')
        binding = 'document_facts'
    else:
        if args.full_vapi:
            plan = json.loads(run([*kc, 'exec', 'deployment/valle-valled', '--', 'valled',
                                   'workflow-plan', '--world-id', 'pdf-acquisition']))
        else:
            plan = json.loads((STATE.parent / 'pdf-acquisition/workflow-plan.json').read_text())
        deployment = plan['deployment_id']
        route = next(r for r in plan['routes'] if r['id'] == 'prose-to-facts')
        binding = route['to_binding_id']
    pods = json.loads(run([*kc, 'get', 'pods', '-l',
                           f'valle.dev/deployment-id={deployment},valle.dev/runner-id={binding}',
                           '-o', 'json']))['items']
    pod = next(p for p in pods if not p['metadata'].get('deletionTimestamp')
               and any('sact/vtransform@' in c['image'] for c in p['spec']['containers'])
               and any(c['type'] == 'Ready' and c['status'] == 'True' for c in p['status'].get('conditions', [])))
    token = run([*kc, 'exec', pod['metadata']['name'], '-c', 'service', '--', 'sh', '-c',
                 'cat "$SACT_AUTH_TOKEN_FILE"']).decode().rstrip('\n')
    api_address = os.environ.get('VAPI_ADDRESS', '127.0.0.1:50051') if args.full_vapi else f'127.0.0.1:{free_port()}'
    api_host, _, api_port_text = api_address.rpartition(':')
    if api_host != '127.0.0.1' or not api_port_text.isdecimal() or not 1 <= int(api_port_text) <= 65535:
        raise RuntimeError('The query bridge requires VAPI_ADDRESS=127.0.0.1:<port>')
    api_port = int(api_port_text)
    port = free_port()
    while port == api_port:
        port = free_port()
    processes = []
    def interrupted(*_):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupted)
    with tempfile.TemporaryDirectory(prefix='valle-fact-query-') as temp:
        temp = Path(temp)
        token_file = temp / 'token'
        token_file.write_text(token)
        config = {'endpoint': f'http://127.0.0.1:{port}', 'token_file': str(token_file),
                  'principal_id': 'valle:vworker', 'space_id': 'valle:public', 'deployment_id': deployment,
                  'binding_id': binding, 'context_space_id': 'facts-lab'}
        config_file = temp / 'config.json'
        config_file.write_text(json.dumps(config))
        with (STATE / 'startup.log').open('w') as log:
            try:
                forward = subprocess.Popen([*kc, 'port-forward', 'pod/' + pod['metadata']['name'],
                                            f'{port}:8086', '--address', '127.0.0.1'], stdout=log, stderr=log)
                processes.append(forward)
                wait_port(port, forward)
                api = subprocess.Popen([str(ROOT / 'target/debug/vapi')], cwd=ROOT,
                    env={**os.environ, 'VAPI_FACT_SERVICE_CONFIG': str(config_file),
                         'VAPI_FACTS_ONLY': 'false' if args.full_vapi else 'true',
                         'VAPI_ADDRESS': api_address}, stdout=log, stderr=log)
                processes.append(api)
                wait_port(api_port, api)
                endpoint = f'http://127.0.0.1:{api_port}'
                if args.command == 'mcp':
                    mcp = subprocess.Popen([str(ROOT / 'target/debug/valle-mcp')],
                        env={**os.environ, 'VALLE_MCP_SPACE_ID': 'facts-lab', 'VALLE_MCP_VAPI_URL': endpoint})
                    processes.append(mcp)
                    if mcp.wait() != 0:
                        raise RuntimeError('The MCP server exited unsuccessfully')
                    return
                if args.command == 'serve':
                    print(f'Query bridge ready. MCP environment: VALLE_MCP_SPACE_ID=facts-lab VALLE_MCP_VAPI_URL={endpoint}', flush=True)
                    print('Keep this terminal open; Ctrl-C closes the bridge and removes temporary credentials.', flush=True)
                    while True:
                        if any(p.poll() is not None for p in processes):
                            raise RuntimeError('A local query process exited')
                        time.sleep(1)
                directory = STATE / 'proofs' / datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')
                directory.mkdir(parents=True)
                def query(name, *filters):
                    path = directory / (name + '.json')
                    command = [sys.executable, str(ROOT / 'scripts/mcp-smoke.py'), '--tool', 'facts',
                        '--space', 'facts-lab', '--vapi-url', endpoint, '--report', str(path), *filters]
                    print(run(command).decode().strip(), flush=True)
                    return json.loads(path.read_text())['result']['structuredContent']
                known = query('known-source', '--subject', SOURCE_SUBJECT, '--predicate', 'mentions_identifier', '--limit', '10')
                assert known['facts'] and all(f['subject'] == SOURCE_SUBJECT for f in known['facts'])
                fact = next(f for f in known['facts'] if f['object'] == 'usdot:913300' and f['definition']['revision'] == 1)
                assert fact['review_status'] == 'unreviewed'
                assert fact['evidence']['page'] == 1 and fact['evidence']['text'] == 'USDOT# 913300'
                assert not known['evidence_content_verified_by_this_tool']
                if query_receipt.is_file():
                    exact = query('known-object', '--object', 'usdot:913300', '--predicate', 'mentions_identifier')
                    assert any(f['fact_id'] == fact['fact_id'] for f in exact['facts'])
                    assert all(f['object'] == 'usdot:913300' for f in exact['facts'])
                    assert exact['next_after'] is None
                    no_object = query('unknown-object', '--object', 'usdot:913300-no-match')
                    assert no_object['facts'] == [] and no_object['next_after'] is None
                empty = query('unknown-source', '--subject', 'document:sha256:' + '0' * 64)
                assert empty['facts'] == [] and empty['next_after'] is None
                all_facts = query('all-facts', '--limit', '50')['facts']
                seen, cursor = [], None
                for index in range(51):
                    page = query(f'page-{index}', '--limit', '1', *(['--after', cursor] if cursor else []))
                    seen.extend(f['fact_id'] for f in page['facts'])
                    cursor = page['next_after']
                    if cursor is None:
                        break
                assert cursor is None and len(seen) == len(set(seen))
                assert set(seen) == {f['fact_id'] for f in all_facts}
                report = {'passed': True, 'deployment_id': deployment, 'binding_id': binding,
                    'path': ['stdio MCP', 'VAPI FactService.QueryFacts', 'resident fact query', 'PostgreSQL ledger'],
                    'known_fact_id': fact['fact_id'], 'known_fact': fact, 'unknown_source_is_empty': True,
                    'pagination_count': len(seen), 'pagination_unique_and_complete': True,
                    'original_evidence_opened': False, 'model_inference_tested': False,
                    'cluster_configuration_changed': False}
                (directory / 'proof.json').write_text(json.dumps(report, indent=2) + '\n')
                print(f'PASS: {directory / "proof.json"}', flush=True)
            finally:
                for process in reversed(processes):
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


if __name__ == '__main__':
    try:
        main()
    except KeyboardInterrupt:
        pass
    except (OSError, RuntimeError, ValueError, StopIteration, AssertionError) as error:
        print(f'Query profile failed: {type(error).__name__}: {error}', file=sys.stderr)
        sys.exit(1)
