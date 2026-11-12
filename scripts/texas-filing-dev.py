#!/usr/bin/env python3
"""Make Vhttp deployable from the Investigation builder for the Texas filing.

On the prepared k3s dev stack this
  * declares Vhttp's `bindings` setting in its catalog entry, so the builder
    can supply schema-checked settings (the image and schema stay pinned);
  * seals the `tec-efile` http_target resource for the Texas Ethics
    Commission origin beside the existing Vhttp resources;
  * builds Vworker from this checkout and makes it the default worker for
    new deployments (workers older than 6c0e975 cannot open an http_target
    resource; existing deployments keep the worker they were compiled with);
  * restarts Valled so all of this takes effect.
Restart VAPI afterwards (`composer-dev.sh vapi --facts`): it copies Valled's
descriptors when it starts. Job paths are pinned by the pipeline's
`allowed_paths`, never by this resource.
"""
import base64
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ORIGIN = 'https://prd.tecprd.ethicsefile.com'
RESOURCE = 'tec-efile'


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


dev = load('facts_dev', ROOT / 'scripts/facts-dev.py')
acquisition = load('pdf_acquisition_dev', ROOT / 'scripts/pdf-acquisition-dev.py')


def clean(document):
    document['metadata'] = {k: v for k, v in document['metadata'].items()
                            if k in ('name', 'namespace', 'labels', 'annotations')}
    return document


def worker_image():
    print('Building Vworker from this checkout', flush=True)
    dev.run(['cargo', 'build', '--offline', '--locked', '-p', 'vworker'], cwd=ROOT, timeout=1200)
    dev.run(['podman', 'start', 'valle-dev-registry'])
    return dev.package({'vworker': ROOT / 'target/debug/vworker'}, 'valle/vworker', 'vworker')


def main():
    worker = worker_image()
    config = json.loads(dev.kc('get', 'configmap', 'valle-valled-env', '-o', 'json'))
    config['data']['VALLE_WORKER_IMAGE'] = worker
    descriptors = json.loads(config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'])
    vhttp = next(d for d in descriptors if d['service_id'] == 'sact.vhttp' and d['version'] == '0.1.0')
    settings = [s for s in vhttp['catalog'].get('configuration', []) if s['name'] != 'bindings']
    vhttp['catalog']['configuration'] = settings + [acquisition.VHTTP_BINDINGS_SETTING]
    config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'] = json.dumps(descriptors)

    secret = json.loads(dev.kc('get', 'secret', 'valle-valled-resources', '-o', 'json'))
    resources = json.loads(base64.b64decode(secret['data']['service-resources.json']))
    entries = resources['components'].setdefault('sact.vhttp', [])
    if not any(e['resource_alias'] == 'minio-primary' for e in entries):
        minio = next(x['resource'] for group in resources['components'].values() for x in group
                     if x['resource_alias'] == 'minio-primary')
        entries.append({'resource_alias': 'minio-primary', 'resource_id': 'minio-primary', 'resource': minio})
    entries[:] = [e for e in entries if e['resource_alias'] != RESOURCE] + [
        {'resource_alias': RESOURCE, 'resource_id': RESOURCE,
         'resource': {'schema_version': 1, 'resource_id': RESOURCE, 'kind': 'http_target',
                      'base_url': ORIGIN, 'headers': {}}}]
    secret['data']['service-resources.json'] = base64.b64encode(json.dumps(resources).encode()).decode()

    dev.apply(clean(config))
    dev.apply(clean(secret))
    dev.kc('rollout', 'restart', dev.CONTROLLER)
    dev.kc('rollout', 'status', dev.CONTROLLER, '--timeout=240s')
    print(json.dumps({'worker_image': worker, 'vhttp_settings': [s['name'] for s in vhttp['catalog']['configuration']],
                      'vhttp_resources': [e['resource_alias'] for e in entries]}, indent=2))


if __name__ == '__main__':
    main()
