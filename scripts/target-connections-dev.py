#!/usr/bin/env python3
"""Write the public target-connection descriptor VAPI resolves source URLs with.

Reads every sealed Vproxy resource in the dev namespace (a secret holding
`vproxy.json`) and keeps only public facts: connection id, origin, approved
paths and whether captures are archived. Public URLs that redirect to an
origin and the non-secret binding template come from PUBLIC below. Tokens,
keys and credentials are never copied. Points VAPI at the file through
`VAPI_TARGET_CONNECTIONS_FILE` in `.local-k3s/composer/vapi.env`.

    python3 scripts/target-connections-dev.py
    systemctl --user restart valle-dev-vapi.service
"""
import base64
import json
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NAMESPACE = os.environ.get('VALLE_K3S_DEV_NAMESPACE', 'valle-dev')
OUT = ROOT / '.local-k3s' / 'composer' / 'target-connections.json'
ENV = ROOT / '.local-k3s' / 'composer' / 'vapi.env'

BINDING = {
    'input_contract': 'target-job-v1',
    'output_contract': 'target-capture-v1',
    'store_connection_id': 'minio-primary',
    'store_id': 'primary',
    'bucket': 'valle-evidence',
    'input_prefix': 'targets/jobs',
    'output_prefix': 'targets/captures',
    'user_agent': 'ValleTarget/0.1',
    'maximum_input_bytes': 4096,
    'maximum_output_bytes': 8388608,
    'timeout_ms': 120000,
}
PUBLIC = {
    # www.fec.gov/files/... answers 302 to the bulk-file bucket, same path.
    'fec-bulk-archive': {
        'public_urls': [{'prefix': 'https://www.fec.gov/files/', 'path_prefix': '/'}],
        'binding': {**BINDING, 'document_zip': {
            'output_contract': 'document.zip', 'output_prefix': 'sources',
            'maximum_document_bytes': 5242880}},
    },
}


def kubectl(*args):
    return subprocess.run(['kubectl', '-n', NAMESPACE, *args], check=True,
                          capture_output=True, text=True).stdout


def main():
    connections = []
    for secret in json.loads(kubectl('get', 'secrets', '-o', 'json'))['items']:
        raw = (secret.get('data') or {}).get('vproxy.json')
        if not raw:
            continue
        config = json.loads(base64.b64decode(raw))
        egress = (config.get('listen') or {}).get('runner_egress') or {}
        for connection_id, target in sorted((config.get('targets') or {}).items()):
            public = PUBLIC.get(connection_id, {})
            connections.append({
                'connection_id': connection_id,
                'scheme': target['scheme'],
                'host': target['host'],
                'port': target.get('port'),
                'allowed_path_prefixes': target.get('allowed_path_prefixes', []),
                'require_archive': egress.get('target') == connection_id and 'archive_index' in egress,
                'public_urls': public.get('public_urls', []),
                'binding': public.get('binding', BINDING),
            })
    OUT.write_text(json.dumps({'schema_version': 1, 'connections': connections}, indent=2) + '\n')
    lines = [line for line in ENV.read_text().splitlines() if not line.startswith('VAPI_TARGET_CONNECTIONS_FILE=')]
    ENV.write_text('\n'.join([*lines, f"VAPI_TARGET_CONNECTIONS_FILE='{OUT}'"]) + '\n')
    for c in connections:
        print(f"{c['connection_id']}: {c['scheme']}://{c['host']} {c['allowed_path_prefixes']} archive={c['require_archive']}")
    print(f'wrote {OUT}')


if __name__ == '__main__':
    main()
