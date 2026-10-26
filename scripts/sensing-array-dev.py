#!/usr/bin/env python3
"""DEVELOPMENT ONLY: the Sensing Array pack's first path on the local k3s stack.

  images    Build Vrf (Sact), Vworker and the Valled/Vroster control image from
            the working trees and push them to the local registry.
  register  Publish Vrf's authored configuration schema, register its native
            descriptor (catalog from sact/services/rust/vrf/catalog.json) with
            Valled, point new deployments at the new Vworker, and roll Valled.
  vapi      Run a VAPI with the pack's descriptors on 127.0.0.1:50052, beside
            (not replacing) the composer-dev VAPI on 50051.
Every command requires --allow-live-stack because it changes or connects to
the existing development stack. This script is not an isolated test runner.
Automatic revert is disabled: restoring an old image does not undo migration
0021 and may leave the old daemon unable to start.

Reuses `.local-k3s/composer/vapi.env` (database, VGate, MinIO) and the
port-forwards started by scripts/composer-dev.sh. Nothing here touches a
receiver: the template's default binding uses Vrf's paced fixture backend.
"""
import argparse, hashlib, json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PARENT = ROOT.parent
SACT = PARENT / 'sact'
STATE = ROOT / '.local-k3s' / 'sensing-array'
BUILD = STATE / 'target'
COMPOSER_ENV = ROOT / '.local-k3s' / 'composer' / 'vapi.env'
NAMESPACE = os.environ.get('VALLE_K3S_DEV_NAMESPACE', 'valle-dev')
REGISTRY = os.environ.get('VALLE_DEV_REGISTRY', 'localhost:5000')
DEMO_VAPI = os.environ.get('SENSING_VAPI_ADDRESS', '127.0.0.1:50052')


def run(args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def kubectl(*args, input=None):
    return run(['kubectl', '-n', NAMESPACE, *args], input=input, capture_output=True).stdout


def composer_env():
    values = {}
    for line in COMPOSER_ENV.read_text().splitlines():
        if '=' in line:
            key, value = line.split('=', 1)
            values[key] = value.strip().strip("'")
    return values


def package(binary: Path, name: str, repository: str) -> dict:
    """Packages a host-built binary with the shared libraries it links, so the
    image does not depend on the base image's glibc matching the host's."""
    with tempfile.TemporaryDirectory(prefix=f'{name}-image-') as context:
        ctx = Path(context)
        rootfs = ctx / 'rootfs'
        rootfs.mkdir()
        run(['strip', '-o', str(ctx / name), str(binary)])
        (ctx / name).chmod(0o755)
        for path in re.findall(r'(/[^\s()]+)', run(['ldd', str(binary)], capture_output=True).stdout):
            source = Path(path)
            if source.is_file():
                target = rootfs / source.relative_to('/')
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(source, target)
        certs = rootfs / 'etc/ssl/certs/ca-certificates.crt'
        certs.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile('/etc/ssl/certs/ca-certificates.crt', certs)
        (ctx / 'Containerfile').write_text(
            'FROM docker.io/library/debian:trixie-slim\nUSER 0\nCOPY rootfs/ /\n'
            f'COPY {name} /usr/local/bin/{name}\nENV LD_LIBRARY_PATH=/lib64\n'
            f'USER 10001:10001\nENTRYPOINT ["/usr/local/bin/{name}"]\n'
        )
        tag = f'{REGISTRY}/{repository}:sensing'
        run(['podman', 'build', '--pull=never', '--network=none', '-q', '-t', tag, str(ctx)],
            stdout=subprocess.DEVNULL)
        digest_file = ctx / 'digest'
        run(['podman', 'push', '-q', '--tls-verify=false', '--digestfile', str(digest_file), tag])
        digest = digest_file.read_text().strip().removeprefix('sha256:')
    return {'repository': f'{REGISTRY}/{repository}', 'digest': {'algorithm': 'sha256', 'hex': digest}}


def images():
    STATE.mkdir(parents=True, exist_ok=True)
    run(['podman', 'start', 'valle-dev-registry'], stdout=subprocess.DEVNULL)
    run(['cargo', 'build', '--locked', '-p', 'vrf'], cwd=SACT)
    run(['cargo', 'build', '--locked', '-p', 'vworker'], cwd=ROOT)
    built = {
        'vrf': package(SACT / 'target/debug/vrf', 'vrf', 'sact/vrf'),
        'vworker': package(ROOT / 'target/debug/vworker', 'vworker', 'valle/vworker'),
    }
    # The control image keeps its own established build.
    run([str(ROOT / 'scripts/k3s-control-dev.sh'), 'images'])
    built['control'] = (ROOT / '.local-k3s/control/image.txt').read_text().strip()
    (STATE / 'images.json').write_text(json.dumps(built, indent=2) + '\n')
    print(json.dumps(built, indent=2))


def upload_schema(env) -> dict:
    schema = SACT / 'schemas/vrf-0.1.0.config.schema.json'
    sha256 = hashlib.sha256(schema.read_bytes()).hexdigest()
    output = run(
        [str(BUILD / 'debug/valled'), 'dev-ingress', 'upload', '--file', str(schema),
         '--expect-sha256', sha256, '--bucket', 'valle-components', '--prefix', 'schemas/vrf/0.1.0',
         '--extension', '.json', '--media-type', 'application/schema+json',
         '--contract', 'service-config-schema', '--allow-http'],
        capture_output=True,
        env={**os.environ, 'MINIO_ENDPOINT': env['MINIO_ENDPOINT'],
             'MINIO_ACCESS_KEY': env['MINIO_ACCESS_KEY'], 'MINIO_SECRET_KEY': env['MINIO_SECRET_KEY']},
    ).stdout
    return json.loads(output)['typed_object_ref']['object']


def register():
    built = json.loads((STATE / 'images.json').read_text())
    env = composer_env()
    # Never replace target/debug/vapi: the existing systemd unit may use it
    # on its next start. Candidate binaries have a separate build directory.
    run(['cargo', 'build', '--locked', '--target-dir', str(BUILD), '-p', 'valled', '-p', 'vapi'], cwd=ROOT)
    descriptor = {
        'service_id': 'sact.vrf',
        'version': '0.1.0',
        'image': built['vrf'],
        # Device locks and capture work directories live on the pod's scratch
        # volume (`SERVICE_SCRATCH_DIR`); the root filesystem is read-only.
        'startup': {'executable': '/usr/local/bin/vrf',
                    'arguments': ['serve', '--state-dir', '/var/lib/valle/scratch/vrf']},
        'http': {'port': 8087, 'liveness_path': '/health/live', 'readiness_path': '/health/ready'},
        'configuration_schema': upload_schema(env),
        'required_resources': ['minio'],
        'accepts': ['rf.capture-request.v1'],
        'emits': ['rf.capture.v1', 'rf.iq.v1'],
        'catalog': json.loads((SACT / 'services/rust/vrf/catalog.json').read_text()),
    }
    config = json.loads(kubectl('get', 'configmap', 'valle-valled-env', '-o', 'json'))
    deployment = json.loads(kubectl('get', 'deployment', 'valle-valled', '-o', 'json'))
    backup = STATE / 'valled-before.json'
    if not backup.exists():
        backup.write_text(json.dumps({
            'configmap': config['data'],
            'image': deployment['spec']['template']['spec']['containers'][0]['image'],
        }, indent=2) + '\n')
        backup.chmod(0o600)
    descriptors = [d for d in json.loads(config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'])
                   if (d['service_id'], d['version']) != ('sact.vrf', '0.1.0')] + [descriptor]
    worker = f"{built['vworker']['repository']}@sha256:{built['vworker']['digest']['hex']}"
    kubectl('patch', 'configmap', 'valle-valled-env', '--type=merge', '--patch', json.dumps({'data': {
        'VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON': json.dumps(descriptors),
        'VALLE_WORKER_IMAGE': worker,
    }}))
    (STATE / 'native-services.json').write_text(json.dumps(descriptors, indent=2) + '\n')
    kubectl('set', 'image', 'deployment/valle-valled', f'valle-valled={built["control"]}')
    kubectl('rollout', 'restart', 'deployment/valle-valled')
    kubectl('rollout', 'status', 'deployment/valle-valled', '--timeout=240s')
    print(f'Valled runs {built["control"]}; new workers use {worker}; vrf descriptor registered.')


def vapi():
    env = {**os.environ, **composer_env(),
           'VAPI_ADDRESS': DEMO_VAPI,
           'VAPI_NATIVE_SERVICE_DESCRIPTORS_FILE': str(STATE / 'native-services.json'),
           'MINIO_ENDPOINT': 'http://127.0.0.1:9000', 'MINIO_ALLOW_HTTP': 'true'}
    binary = BUILD / 'debug/vapi'
    if not binary.is_file():
        sys.exit('No candidate VAPI build exists. This command will not use the live service executable.')
    os.execve(str(binary), [str(binary)], env)


def revert():
    sys.exit('Automatic revert is disabled: the old image may reject migration 0021. '
             'Prepare and approve a database-compatible recovery plan first.')


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('command', choices=['images', 'register', 'vapi', 'revert'])
    parser.add_argument('--allow-live-stack', action='store_true',
                        help='Explicitly permit effects on the existing development stack; VAPI may migrate its shared database.')
    args = parser.parse_args(argv)
    if not args.allow_live_stack:
        parser.error('Refusing to access the existing stack without --allow-live-stack. '
                     'Use a disposable environment for isolated verification.')
    commands = {'images': images, 'register': register, 'vapi': vapi, 'revert': revert}
    commands[args.command]()


if __name__ == '__main__':
    main()
