#!/usr/bin/env python3
"""Enable per-deployment workflow routers on the prepared k3s dev stack.

Rebuilds the control image (Valled + Vroster) from this checkout, pushes it to
the local registry, creates the Vroster database Secret, and points Valled at
that image so every newly deployed routed pipeline gets its own pinned router.
Existing script-started routers are left alone.
"""
import importlib.util
import json
from pathlib import Path
import shutil

ROOT = Path(__file__).resolve().parents[1]
STATE = ROOT / '.local-k3s' / 'router'


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


dev = load('facts_dev', ROOT / 'scripts/facts-dev.py')


def main():
    print('Building Valled and Vroster', flush=True)
    dev.run(['cargo', 'build', '--offline', '--locked', '-p', 'valled', '-p', 'vroster'], cwd=ROOT, timeout=1200)
    dev.run(['podman', 'start', 'valle-dev-registry'])
    image = dev.package({'valled': ROOT / 'target/debug/valled', 'vroster': ROOT / 'target/debug/vroster',
                         'kubectl': Path(shutil.which('kubectl')), 'nats': Path(shutil.which('nats'))},
                        'valle/control', 'valled')
    # Vroster has its own database; sharing Valled's collides in sqlx's
    # migration table. Reuse the URL the bootstrap renderer already sealed.
    database_url = json.loads(dev.kc('get', 'secret', 'valle-valled-env', '-o', 'json'))['data']['DATABASE_URL']
    import base64
    url = base64.b64decode(database_url).decode()
    url = url.rsplit('/', 1)[0] + '/vroster'
    dev.apply({'apiVersion': 'v1', 'kind': 'Secret', 'type': 'Opaque',
               'metadata': {'name': 'valle-vroster-db', 'namespace': dev.NAMESPACE,
                            'labels': {'app.kubernetes.io/managed-by': 'valle-bootstrap',
                                       'app.kubernetes.io/part-of': 'valle-control'}},
               'stringData': {'DATABASE_URL': url}})
    dev.kc('patch', 'configmap', 'valle-valled-env', '--type=merge', '-p', json.dumps({'data': {
        'VALLE_ROUTER_IMAGE': image, 'VALLE_ROUTER_ALLOW_INSECURE_DEVELOPMENT': 'true'}}))
    dev.kc('set', 'image', dev.CONTROLLER, f'valle-valled={image}')
    dev.kc('patch', dev.CONTROLLER, '--type=strategic', '-p', json.dumps({'spec': {'template': {'metadata': {
        'annotations': {'valle.dev/router-image': image.rsplit(':', 1)[-1][:32]}}}}}))
    dev.kc('rollout', 'status', dev.CONTROLLER, '--timeout=240s')
    dev.save(STATE / 'router.json', {'control_image': image})
    print(json.dumps({'control_image': image}, indent=2))


if __name__ == '__main__':
    main()
