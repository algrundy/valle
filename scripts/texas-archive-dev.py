#!/usr/bin/env python3
"""Install the single-origin Texas archive path on the prepared Valle dev cluster.

The capture broker is scoped to this deployment. Vproxy and Vnet use the
existing MinIO evidence bucket and dedicated prefixes. Backups of the previous
Valled configuration and sealed resources stay in the private dev state.
"""
import base64
import importlib.util
import json
import os
import secrets
import shutil
import tempfile
from pathlib import Path

# Reuse the existing Texas controller and schema installation helpers.
spec = importlib.util.spec_from_file_location(
    'texas_filing_dev', Path(__file__).with_name('texas-filing-dev.py'))
texas = importlib.util.module_from_spec(spec)
spec.loader.exec_module(texas)
dev = texas.dev
ROOT = texas.ROOT
STATE = ROOT / '.local-k3s' / 'texas-archive'
APP = 'texas-archive'
ARCHIVE_TARGET = 'texas'
HOST = f'{APP}.{dev.NAMESPACE}.svc.cluster.local'
RESOURCE = 'tec-efile-archive'
PREFIX = 'texas-archive'
SUBJECT = f'valle.{PREFIX}'
DOC_PATHS = [
    '/public/cf/2026/pdfs/ScrubbedReport_101040189.PDF',
    '/public/cf/2026/pdfs/ScrubbedReport_101035303.PDF',
]


def tls_material():
    with tempfile.TemporaryDirectory(prefix='texas-archive-tls-') as path:
        folder = Path(path)
        dev.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '365',
                 '-subj', '/CN=Valle Texas archive local CA',
                 '-keyout', 'ca.key', '-out', 'ca.pem'], cwd=folder)
        dev.run(['openssl', 'req', '-newkey', 'rsa:2048', '-nodes',
                 '-subj', f'/CN={HOST}', '-keyout', 'tls.key', '-out', 'tls.csr'], cwd=folder)
        (folder / 'ext').write_text(f'subjectAltName=DNS:{HOST}\nextendedKeyUsage=serverAuth\n')
        dev.run(['openssl', 'x509', '-req', '-in', 'tls.csr', '-CA', 'ca.pem',
                 '-CAkey', 'ca.key', '-CAcreateserial', '-days', '365',
                 '-extfile', 'ext', '-out', 'tls.pem'], cwd=folder)
        return {name: (folder / name).read_text() for name in ['ca.pem', 'tls.key', 'tls.pem']}


def config():
    example = json.loads((ROOT / 'crates/vproxy/examples/vproxy.example.json').read_text())
    target = example['targets']['sec-edgar']
    target.update(host='prd.tecprd.ethicsefile.com', allowed_path_prefixes=DOC_PATHS,
                  allowed_methods=['GET'], max_concurrency=2,
                  rate_limit={'requests_per_second': 1, 'burst': 1})
    target['timeouts']['total_ms'] = 30_000
    template = example['templates'][0]
    template['limits'].update(max_fetches=1, max_total_bytes=3145728, max_duration_ms=30_000)
    return {
        'schema_version': 1, 'namespace': PREFIX,
        'nats': {'url': 'nats://127.0.0.1:4222', 'token_file': '/private/nats.token',
                 'work_subject': SUBJECT + '.work', 'capture_subject': SUBJECT + '.capture',
                 'failure_subject': SUBJECT + '.failure', 'consumer_name': APP, 'max_ack_pending': 16},
        'staging': {'url': 's3://valle-evidence', 'prefix': PREFIX + '/staging'},
        'listen': {'uds_path': '/tmp/vproxy-egress.sock', 'readiness_addr': '0.0.0.0:9180', 'runner_egress': {
            'listen_addr': '0.0.0.0:3129', 'token_file': '/private/runner.token', 'target': RESOURCE,
            'tls': {'cert_file': '/private/tls.pem', 'key_file': '/private/tls.key'},
            'archive_index': {'url': 's3://valle-evidence', 'prefix': PREFIX + '/index'},
            'capture_policy': 'pdf', 'user_agent_profile': 'filing', 'template': template['template'],
        }},
        'limits': {**example['limits'], 'max_in_flight': 2, 'pingora_threads': 2,
                   'drain_seconds': 5, 'memory_budget_bytes': 16777216},
        'targets': {RESOURCE: target},
        'user_agent_profiles': {'filing': {'user_agent': 'ValleTarget/0.1', 'accept': 'application/pdf',
                                           'accept_encoding': 'identity'}},
        'capture_policies': {'pdf': {'max_response_bytes': 3145728, 'capture_statuses': ['200'],
                                     'content_types': ['application/pdf', 'application/octet-stream'],
                                     'follow_redirects': False, 'max_attempts': 3,
                                     'retry_after_cap_seconds': 15, 'backoff_base_ms': 500}},
        'templates': [template],
    }


def secret_data():
    path = STATE / 'archive-secret.json'
    if path.exists():
        return json.loads(path.read_text())
    data = tls_material()
    data['runner.token'] = secrets.token_hex(32)
    data['nats.token'] = secrets.token_hex(32)
    data['nats.conf'] = ('listen: "127.0.0.1:4222"\njetstream { store_dir: "/data" }\n'
                         f'authorization {{ token: "{data["nats.token"]}" }}\n')
    dev.save(path, data)
    return data


def install_runtime(image, data):
    labels = {'app.kubernetes.io/name': 'vproxy', 'valle.dev/archive-target': ARCHIVE_TARGET}
    def apply(api, kind, spec):
        dev.apply({'apiVersion': api, 'kind': kind,
                   'metadata': {'name': APP, 'namespace': dev.NAMESPACE}, **spec})
    settings = config()
    policy = settings['listen']['runner_egress']['capture_policy']
    capture_limit = settings['capture_policies'][policy]['max_response_bytes']
    apply('v1', 'Secret', {'stringData': {**data, 'vproxy.json': json.dumps(settings)}})
    apply('v1', 'PersistentVolumeClaim', {'spec': {
        'accessModes': ['ReadWriteOnce'], 'resources': {'requests': {'storage': '1Gi'}},
    }})
    apply('v1', 'Service', {'spec': {
        'selector': labels, 'ports': [{'name': 'https', 'port': 3129, 'targetPort': 3129}],
    }})
    # Only native acquisition runner pods can reach the target proxy.
    apply('networking.k8s.io/v1', 'NetworkPolicy', {'spec': {
        'podSelector': {'matchLabels': labels}, 'policyTypes': ['Ingress'],
        'ingress': [{'from': [{'podSelector': {'matchLabels': {'valle.dev/service': 'sact.vhttp'}}}],
                     'ports': [{'port': 3129, 'protocol': 'TCP'}]}],
    }})
    mount = lambda name, path: {'name': name, 'mountPath': path}
    minio_env = [{'name': key, 'valueFrom': {'secretKeyRef': {'name': 'valle-dev-infra', 'key': key}}}
                 for key in ['MINIO_ACCESS_KEY', 'MINIO_SECRET_KEY']]
    values = {
        'MINIO_ENDPOINT': f'http://minio.{dev.NAMESPACE}.svc.cluster.local:9000', 'MINIO_ALLOW_HTTP': 'true',
        'VNET_NATS_URL': 'nats://127.0.0.1:4222', 'VNET_NATS_TOKEN_FILE': '/private/nats.token',
        'VNET_CAPTURE_SUBJECT': SUBJECT + '.capture', 'VNET_RECEIPT_SUBJECT': SUBJECT + '.receipt',
        'VNET_DEAD_LETTER_SUBJECT': SUBJECT + '.dlq', 'VNET_CONSUMER_NAME': APP,
        'VNET_STAGING_URL': 's3://valle-evidence', 'VNET_STAGING_PREFIX': PREFIX + '/staging',
        'VNET_OUTPUT_URL': 's3://valle-evidence', 'VNET_OUTPUT_PREFIX': PREFIX + '/warc',
        'VNET_INDEX_PREFIX': PREFIX + '/index', 'VNET_MAX_CAPTURE_BYTES': str(capture_limit),
        'VNET_BATCH_FLUSH_INTERVAL_MS': '200',
    }
    env = minio_env + [{'name': key, 'value': value} for key, value in values.items()]
    private = [mount('private', '/private')]
    initialize = f'''until vnet init-streams; do sleep 2; done
umask 077
export XDG_CONFIG_HOME=/tmp/texas-archive-nats NATS_TOKEN="$(cat /private/nats.token)"
mkdir -p "$XDG_CONFIG_HOME"
nats --server nats://127.0.0.1:4222 context add texas-archive --select >/dev/null
for suffix in work failure; do
  name="TEXAS_ARCHIVE_$suffix"
  nats --context texas-archive stream info "$name" >/dev/null 2>&1 ||
    nats --context texas-archive stream add "$name" --subjects "{SUBJECT}.$suffix" --storage file --discard new --defaults
done
unset NATS_TOKEN
exec vnet run
'''
    containers = [
        {'name': 'nats', 'image': 'docker.io/library/nats:2.11-alpine',
         'args': ['-c', '/private/nats.conf'],
         'securityContext': {'runAsUser': 10001, 'runAsGroup': 10001},
         'volumeMounts': [*private, mount('nats-data', '/data')]},
        {'name': 'vnet', 'image': image, 'command': ['/bin/sh', '-ec', initialize],
         'env': env, 'volumeMounts': private},
        {'name': 'vproxy', 'image': image,
         'command': ['/usr/local/bin/vproxy', '--config', '/private/vproxy.json', 'run'],
         'env': minio_env + [item for item in env if item['name'] in ('MINIO_ENDPOINT', 'MINIO_ALLOW_HTTP')],
         'volumeMounts': private, 'readinessProbe': {
             'httpGet': {'path': '/readyz', 'port': 9180}, 'periodSeconds': 3}},
    ]
    apply('apps/v1', 'Deployment', {'spec': {
        'replicas': 1, 'strategy': {'type': 'Recreate'}, 'selector': {'matchLabels': labels},
        'template': {'metadata': {'labels': labels}, 'spec': {
            'securityContext': {'fsGroup': 10001},
            'volumes': [
                {'name': 'source', 'secret': {'secretName': APP}},
                {'name': 'private', 'emptyDir': {'medium': 'Memory'}},
                {'name': 'nats-data', 'persistentVolumeClaim': {'claimName': APP}},
            ],
            'initContainers': [{
                'name': 'install-private', 'image': image, 'securityContext': {'runAsUser': 0},
                'command': ['/bin/sh', '-ec', 'cp -L /source/* /private/ && chown 10001:10001 /private/* && chmod 600 /private/*'],
                'volumeMounts': [*private, mount('source', '/source')],
            }],
            'containers': containers,
        }},
    }})
    dev.kc('rollout', 'status', f'deployment/{APP}', '--timeout=90s')
    dev.execute(f'deployment/{APP}', 'vproxy', '--config', '/private/vproxy.json', 'check', container='vproxy')


def install_binding(data, vhttp, control, worker):
    config_map = json.loads(dev.kc('get', 'configmap', 'valle-valled-env', '-o', 'json'))
    resources_secret = json.loads(dev.kc('get', 'secret', 'valle-valled-resources', '-o', 'json'))
    controller = json.loads(dev.kc('get', dev.CONTROLLER, '-o', 'json'))
    backup = STATE / 'controller-before.json'
    if not backup.exists():
        dev.save(backup, {
            'config': texas.clean(config_map), 'resources': texas.clean(resources_secret),
            'image': controller['spec']['template']['spec']['containers'][0]['image'],
            'container': controller['spec']['template']['spec']['containers'][0]['name'],
        })
    else:
        texas.clean(config_map)
        texas.clean(resources_secret)
    schema = texas.acquisition.upload_schema()
    descriptors = json.loads(config_map['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'])
    descriptor = texas.acquisition.descriptor(vhttp, schema)
    descriptors = [d for d in descriptors if (d['service_id'], d['version']) != ('sact.vhttp', '0.1.0')]
    config_map['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'] = json.dumps([*descriptors, descriptor])
    config_map['data']['VALLE_WORKER_IMAGE'] = worker
    resources = json.loads(base64.b64decode(resources_secret['data']['service-resources.json']))
    entries = resources['components']['sact.vhttp']
    origin = next(e['resource'] for e in entries if e['resource_alias'] == texas.RESOURCE)
    archive = {**origin, 'resource_id': RESOURCE, 'proxy_url': f'https://{HOST}:3129',
               'proxy_token': data['runner.token'], 'proxy_ca_pem': data['ca.pem']}
    entries[:] = [e for e in entries if e['resource_alias'] != RESOURCE] + [
        {'resource_alias': RESOURCE, 'resource_id': RESOURCE, 'resource': archive},
    ]
    resources_secret['data']['service-resources.json'] = base64.b64encode(json.dumps(resources).encode()).decode()
    dev.apply(config_map)
    dev.apply(resources_secret)
    container = controller['spec']['template']['spec']['containers'][0]['name']
    old_image = controller['spec']['template']['spec']['containers'][0]['image']
    if old_image == control:
        dev.kc('rollout', 'restart', dev.CONTROLLER)
    else:
        dev.kc('set', 'image', dev.CONTROLLER, f'{container}={control}')
    dev.kc('rollout', 'status', dev.CONTROLLER, '--timeout=120s')


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--vhttp-image', required=True)
    args = parser.parse_args()
    os.umask(0o077)
    data = secret_data()
    dev.run(['cargo', 'build', '--offline', '--locked', '-p', 'vproxy', '-p', 'vnet',
             '-p', 'valled', '-p', 'vroster', '-p', 'vworker', '-p', 'vapi'], cwd=ROOT, timeout=1200)
    target = ROOT / 'target/debug'
    tools = {name: Path(shutil.which(name)) for name in ['nats', 'kubectl']}
    image = dev.package({'vproxy': target / 'vproxy', 'vnet': target / 'vnet', 'nats': tools['nats']},
                        'valle/texas-archive', 'vnet')
    install_runtime(image, data)
    control = dev.package({'valled': target / 'valled', 'vroster': target / 'vroster', **tools},
                          'valle/control', 'valled')
    worker = dev.package({'vworker': target / 'vworker'}, 'valle/vworker', 'vworker')
    install_binding(data, args.vhttp_image, control, worker)
    print('Texas archive services and sealed target installed. Refresh the local VAPI before deploying a new draft.')


if __name__ == '__main__':
    main()
