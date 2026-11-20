#!/usr/bin/env python3
"""Development public-PDF acquisition world: build, deploy, and prove one fetch.

The deployed Vhttp service fetches one public PDF itself; Vroster routes the
verified PDF to Vextract, its text to Vprose, and requests Valled admission of
the fact job, which pins the definition revision. Uses the existing in-cluster
controller, backing services, fact catalog and ledger (`facts-dev.py deploy`).
Secrets stay in 0600 state files or Kubernetes Secrets.
"""
import argparse
import base64
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
SACT = ROOT.parent / 'sact'
STATE = ROOT / '.local-k3s' / 'pdf-acquisition'
WORLD = 'pdf-acquisition'
WORLD_FILE = ROOT / 'crates/valled/examples/pdf-acquisition/pdf-acquisition.val'
SOURCE_PATH = '/content/pkg/FR-2024-05-10/pdf/2024-10270.pdf'
SOURCE_ORIGIN = 'https://www.govinfo.gov'
DEFINITION = 'document-mentions-usdot'
VHTTP_PORT = 8085


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


dev = load('facts_dev', ROOT / 'scripts/facts-dev.py')
manifests = load('k3s_control_manifests', ROOT / 'scripts/k3s-control-manifests.py')
CONTROLLER, NAMESPACE = dev.CONTROLLER, dev.NAMESPACE


def save(path, value):
    dev.save(path, value)
    return value


def remote_file(path, data):
    dev.execute(CONTROLLER, 'sh', '-c', 'cat > "$1"', 'sh', path, data=data)
    return path


def images():
    print('Building the controller (Valled admission, Vroster routing) and the Vhttp image', flush=True)
    dev.run(['cargo', 'build', '--offline', '--locked', '-p', 'valled', '-p', 'vroster', '-p', 'vworker'], cwd=ROOT, timeout=1200)
    dev.run(['podman', 'start', 'valle-dev-registry'])
    control = dev.package({'valled': ROOT / 'target/debug/valled', 'vroster': ROOT / 'target/debug/vroster',
                           'kubectl': Path(shutil.which('kubectl')), 'nats': Path(shutil.which('nats'))},
                          'valle/control', 'valled')
    # Jobs carry the workflow plan, which now names a route's definition, so
    # this world's workers must understand the current plan schema.
    worker = dev.package({'vworker': ROOT / 'target/debug/vworker'}, 'valle/vworker', 'vworker')
    tag = 'localhost:5000/sact/vhttp:pdf-acquisition'
    dev.run(['podman', 'build', '-q', '-f', 'services/node/http-target/Dockerfile', '-t', tag, '.'], cwd=SACT, timeout=900)
    with tempfile.TemporaryDirectory() as folder:
        digest = Path(folder) / 'digest'
        dev.run(['podman', 'push', '-q', '--tls-verify=false', '--digestfile', str(digest), tag])
        vhttp = 'localhost:5000/sact/vhttp@' + digest.read_text().strip()
    print(json.dumps(save(STATE / 'images.json', {'control': control, 'vhttp': vhttp, 'worker': worker}), indent=2))


def upload_schema():
    data = (SACT / 'schemas/vhttp-0.1.0.config.schema.json').read_bytes()
    path = remote_file('/tmp/pdf-acquisition-vhttp-schema.json', data)
    try:
        return json.loads(dev.execute(CONTROLLER, 'valled', 'dev-ingress', 'upload', '--file', path,
            '--expect-sha256', hashlib.sha256(data).hexdigest(), '--bucket', 'valle-components',
            '--prefix', 'schemas/vhttp/0.1.0', '--extension', '.json', '--media-type', 'application/schema+json',
            '--contract', 'service-config-schema'))['typed_object_ref']['object']
    finally:
        dev.execute(CONTROLLER, 'rm', '-f', path)


# The builder may supply Vhttp's `bindings`; Valled still checks the full
# generated configuration against the pinned schema.
VHTTP_BINDINGS_SETTING = {
    'name': 'bindings', 'label': 'Target bindings',
    'description': 'Sealed target connection, exact allowed paths, limits, and optional verified PDF or ZIP publication.',
    'kind': 'object', 'required': True, 'default_value': None, 'choices': [], 'sensitive': False,
    'apply_mode': 'deployment'}


def descriptor(image, schema):
    repository, digest = image.split('@sha256:')
    port = lambda contract, required: {'name': contract, 'label': contract, 'description': '', 'contract': contract,
                                       'required': required, 'multiple': False}
    return {'service_id': 'sact.vhttp', 'version': '0.1.0',
            'image': {'repository': repository, 'digest': {'algorithm': 'sha256', 'hex': digest}},
            'startup': {'executable': 'node', 'arguments': ['/app/services/node/http-target/main.ts', 'serve']},
            'http': {'port': VHTTP_PORT, 'liveness_path': '/health/live', 'readiness_path': '/health/ready'},
            'configuration_schema': schema, 'required_resources': ['minio', 'http_target'],
            'accepts': ['target-job-v1'], 'emits': ['target-capture-v1', 'document.pdf', 'document.zip'],
            'catalog': {'reference': 'catalog/vhttp', 'display_name': 'HTTP target',
                        'description': 'Bounded fetches from one sealed origin, with optional verified PDF or ZIP publication.',
                        'kind': 'service', 'execution_mode': 'resident', 'role': 'acquisition', 'default_pool': 'acquisition',
                        'inputs': [port('target-job-v1', True)],
                        'outputs': [port('target-capture-v1', False), port('document.pdf', False), port('document.zip', False)],
                        'configuration': [VHTTP_BINDINGS_SETTING], 'tags': ['acquisition']}}


def deploy():
    started = time.monotonic()
    image = json.loads((STATE / 'images.json').read_text())
    config = json.loads(dev.kc('get', 'configmap', 'valle-valled-env', '-o', 'json'))
    secret = json.loads(dev.kc('get', 'secret', 'valle-valled-resources', '-o', 'json'))
    if not (STATE / 'controller-before.json').exists():
        save(STATE / 'controller-before.json', {'deployment': json.loads(dev.kc('get', CONTROLLER, '-o', 'json')),
                                                'config': config, 'resources': secret})
    active = json.loads(dev.execute(CONTROLLER, 'valled', 'transform', 'show', '--transform-id', DEFINITION,
                                    '--tenant-id', 'local', '--space-id', 'facts-lab'))
    print(f'Fact definition {DEFINITION} is active at revision {active["revision"]}', flush=True)

    native = descriptor(image['vhttp'], upload_schema())
    descriptors = json.loads(config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'])
    descriptors = [x for x in descriptors if x['service_id'] != 'sact.vhttp'] + [native]
    config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'] = json.dumps(descriptors)
    resources = json.loads(base64.b64decode(secret['data']['service-resources.json']))
    minio = next(x['resource'] for entries in resources['components'].values() for x in entries
                 if x['resource_alias'] == 'minio-primary')
    # The origin is sealed configuration; a job can only name a path under it.
    resources['components']['sact.vhttp'] = [
        {'resource_alias': 'minio-primary', 'resource_id': 'minio-primary', 'resource': minio},
        {'resource_alias': 'govinfo', 'resource_id': 'govinfo',
         'resource': {'schema_version': 1, 'resource_id': 'govinfo', 'kind': 'http_target',
                      'base_url': SOURCE_ORIGIN, 'headers': {}}}]
    secret['data']['service-resources.json'] = base64.b64encode(json.dumps(resources).encode()).decode()
    # A deployment pins its worker image when it compiles, so this default is
    # set only while this world is submitted and restored afterwards; existing
    # deployments keep the images they were compiled with.
    original_worker = config['data']['VALLE_WORKER_IMAGE']
    config['data']['VALLE_WORKER_IMAGE'] = image['worker']
    for document in (config, secret):
        document['metadata'] = {k: v for k, v in document['metadata'].items()
                                if k in ('name', 'namespace', 'labels', 'annotations')}
    dev.apply(config)
    dev.apply(secret)
    revision = hashlib.sha256(json.dumps([descriptors, resources], sort_keys=True).encode()).hexdigest()
    patch = {'spec': {'template': {'metadata': {'annotations': {'valle.dev/pdf-acquisition-config-digest': revision}},
             'spec': {'containers': [{'name': 'valle-valled', 'image': image['control']}]}}}}
    print('Updating the existing controller with the Vhttp descriptor, sealed origin and admission consumer', flush=True)
    dev.kc('patch', CONTROLLER, '--type=strategic', '-p', json.dumps(patch))
    dev.kc('rollout', 'status', CONTROLLER, '--timeout=240s')

    source = WORLD_FILE.read_bytes()
    path = remote_file('/tmp/pdf-acquisition-world.val', source)
    try:
        key = 'pdf-acquisition-world-' + hashlib.sha256(
            source + json.dumps([native, image['worker']], sort_keys=True).encode()).hexdigest()[:24]
        submitted = json.loads(dev.execute(CONTROLLER, 'valled', 'submit', '--file', path, '--idempotency-key', key,
                                           '--wait-seconds', '420'))
    finally:
        dev.execute(CONTROLLER, 'rm', '-f', path)
    save(STATE / 'submission.json', submitted)
    if submitted.get('wait', {}).get('result', {}).get('status') != 'compiled':
        raise RuntimeError('World did not activate; inspect .local-k3s/pdf-acquisition/submission.json')
    config['data']['VALLE_WORKER_IMAGE'] = original_worker
    dev.apply(config)
    dev.kc('patch', CONTROLLER, '--type=strategic', '-p', json.dumps({'spec': {'template': {'metadata': {'annotations': {
        'valle.dev/pdf-acquisition-config-digest': revision + '-restored-worker'}}}}}))
    dev.kc('rollout', 'status', CONTROLLER, '--timeout=240s')

    # Vroster for this world runs the new control image on the active plan.
    plan = json.loads(dev.execute(CONTROLLER, 'valled', 'workflow-plan', '--world-id', WORLD))
    save(STATE / 'workflow-plan.json', plan)
    render_root = STATE / 'render'
    (render_root / 'control').mkdir(parents=True, exist_ok=True)
    (render_root / 'control/image.txt').write_text(image['control'] + '\n')
    save(render_root / 'control/workflow-plan.json', plan)
    shutil.copyfile(ROOT / '.local-k3s/infra.env', render_root / 'infra.env')
    os.chmod(render_root / 'infra.env', 0o600)
    manifests.render(render_root, NAMESPACE, WORLD, 'workflow')
    dev.kc('apply', '-f', str(render_root / 'control/workflow.json'))
    dev.kc('rollout', 'status', 'deployment/valle-vroster-' + WORLD, '--timeout=240s')
    report = {'deployment_id': plan['deployment_id'], 'routes': [r['id'] for r in plan['routes']],
              'transform_routes': {r['id']: r['transform_id'] for r in plan['routes'] if r.get('transform_id')},
              'vhttp_descriptor_image': image['vhttp'], 'control_image': image['control'],
              'deploy_seconds': round(time.monotonic() - started)}
    print(json.dumps(save(STATE / 'deployment.json', report), indent=2))


def prove():
    started = time.monotonic()
    run_id = 'pdf-proof-' + datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ') + '-' + uuid.uuid4().hex[:8]
    directory = STATE / 'proofs' / run_id
    directory.mkdir(parents=True)
    remote = '/tmp/' + run_id
    dev.execute(CONTROLLER, 'mkdir', '-p', remote)
    record = lambda name, value: save(directory / name, value)

    def put(name, value):
        return remote_file(remote + '/' + name, value if isinstance(value, bytes) else json.dumps(value).encode())

    def wait(action, label, seconds=420):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            value = action()
            if value:
                return value
            time.sleep(3)
        raise RuntimeError('Timed out waiting for ' + label)

    def catalog(execution, contract):
        assert all(c.isalnum() or c in '-.' for c in execution + contract)
        return json.loads(dev.sql(f'''SELECT coalesce(json_agg(json_build_object('source_job_id',source_job_id,
          'deployment_id',deployment_id,'contract',contract,'object',json_build_object('store_id',object_store_id,
          'bucket',object_bucket,'object_key',object_key,'digest',json_build_object('algorithm',object_digest_algo,
          'hex',object_digest_hex),'size_bytes',object_size_bytes,'media_type',object_media_type)) ORDER BY output_index), '[]'::json)
          FROM vroster_output_catalog WHERE execution_id='{execution}' AND contract='{contract}' AND scope_visibility='public';''',
          'vroster'))

    def fetch(name, reference, raw=False):
        target = remote + '/' + name
        report = record(name + '.verify.json', json.loads(dev.execute(CONTROLLER, 'valled', 'dev-ingress', 'verify',
            '--reference', put(name + '.ref.json', reference), '--save', target)))
        assert report['verified'], name
        data = dev.execute(CONTROLLER, 'cat', target)
        return (data if raw else json.loads(data)), report

    def nats(*command, data=None):
        return dev.execute(CONTROLLER, 'nats', '--no-context', '--server',
                           f'nats://nats.{NAMESPACE}.svc.cluster.local:4222', *command, data=data)

    def facts_count(output_key=None):
        where = "tenant_id='local' AND space_id='facts-lab'"
        return int(dev.sql(f'SELECT count(*) FROM fact_assertions WHERE {where}', dev.DATABASE))

    original_active = json.loads(dev.execute(CONTROLLER, 'valled', 'transform', 'show', '--transform-id', DEFINITION,
                                             '--tenant-id', 'local', '--space-id', 'facts-lab'))
    restore = False
    try:
        plan = json.loads((STATE / 'workflow-plan.json').read_text())
        job_bytes = json.dumps({'schema_version': 1, 'path': SOURCE_PATH, 'method': 'GET'}).encode()
        uploaded = json.loads(dev.execute(CONTROLLER, 'valled', 'dev-ingress', 'upload', '--file', put('job.json', job_bytes),
            '--expect-sha256', hashlib.sha256(job_bytes).hexdigest(), '--bucket', 'valle-evidence', '--prefix', 'targets/jobs',
            '--extension', '.json', '--media-type', 'application/json', '--contract', 'target-job-v1'))
        job_ref = record('target-job.ingress.json', uploaded)['typed_object_ref']
        print('Scheduling one bounded target job; the deployed Vhttp fetches the public PDF itself', flush=True)
        work = {'world_id': WORLD, 'system_id': 'vhttp', 'execution_id': run_id, 'trace_id': run_id,
                'idempotency_key': run_id, 'inputs': [job_ref]}
        scheduled = record('vhttp.schedule.json',
                           json.loads(dev.execute(CONTROLLER, 'valled', 'schedule', '--file', put('work.json', work))))
        stages = {}
        for contract in ['target-capture-v1', 'document.pdf', 'document-text-v1', 'prose-observations-v1', 'fact-assertions-v1']:
            stages[contract] = wait(lambda: catalog(run_id, contract), contract)
            assert len(stages[contract]) == 1, (contract, stages[contract])
            stages[contract] = stages[contract][0]
            print(f'  {contract}: job {stages[contract]["source_job_id"]}', flush=True)
        record('catalog.json', stages)

        capture, _ = fetch('capture', stages['target-capture-v1']['object'])
        pdf, pdf_report = fetch('document', stages['document.pdf']['object'], raw=True)
        source_sha256 = hashlib.sha256(pdf).hexdigest()
        assert capture['final_url'] == SOURCE_ORIGIN + SOURCE_PATH and capture['status'] == 200
        assert capture['body_sha256'] == source_sha256 == pdf_report['sha256']
        assert base64.b64decode(capture['body_base64']) == pdf and pdf.startswith(b'%PDF-')
        text, _ = fetch('document-text', stages['document-text-v1']['object'])
        assert text['source']['object'] == stages['document.pdf']['object'] and text['source']['sha256'] == source_sha256
        prose, _ = fetch('prose-observations', stages['prose-observations-v1']['object'])
        mentions = sorted({m['value'] for m in prose['mentions'] if m['type'] == 'USDOT'})
        batch, _ = fetch('fact-assertions', stages['fact-assertions-v1']['object'])
        facts = batch['assertions']
        assert facts and {f['object'].removeprefix('usdot:') for f in facts} == set(mentions)
        assert batch['definition']['id'] == DEFINITION and batch['definition']['revision'] == original_active['revision']
        for fact in facts:
            evidence = fact['evidence']
            assert fact['review_status'] == 'unreviewed'
            assert evidence['evidence_ref'] == f"pdf:sha256:{source_sha256}#page={evidence['page']}"
            page = next(p for p in text['pages'] if p['page'] == evidence['page'])
            assert page['start'] <= evidence['start'] < evidence['end'] <= page['end']
            assert text['canonical_text'][evidence['start']:evidence['end']] == evidence['text']

        # The fact job was admitted by Valled from the route, not scheduled.
        fact_job = stages['fact-assertions-v1']['source_job_id']
        assert all(c.isalnum() or c == '-' for c in fact_job)
        selection = json.loads(dev.sql(f"""SELECT json_build_object('idempotency_key',idempotency_key,'transform_id',transform_id,
            'revision',revision,'digest',digest,'world_id',world_id,'binding_id',binding_id)
            FROM transform_job_selections WHERE job_id='{fact_job}'"""))
        assert selection['idempotency_key'].startswith('route-') and selection['transform_id'] == DEFINITION
        assert selection['revision'] == original_active['revision']
        job = json.loads(dev.sql(f"SELECT payload FROM jobs WHERE id='{fact_job}'"))
        trail = [entry['binding_id'] for entry in job['workflow']['trail']]
        assert trail == ['vhttp', 'vextract', 'vprose'], trail
        assert job['execution']['execution_id'] == run_id and job['execution']['trace_id'] == run_id
        outbox = json.loads(dev.sql(f"""SELECT json_build_object('dispatch_id',dispatch_id,'subject',subject,'published',published_at IS NOT NULL,
            'envelope',envelope) FROM vroster_workflow_outbox WHERE deployment_id='{plan['deployment_id']}'
            AND dispatch_id='{selection['idempotency_key']}'""", 'vroster'))
        assert outbox['subject'].endswith('.admissions') and outbox['published']
        record('admission.json', {'selection': selection, 'vroster_outbox': {k: outbox[k] for k in ('dispatch_id', 'subject')},
                                  'trail': job['workflow']['trail']})

        print('Replaying the admission after moving activation, then the admitted work through JetStream', flush=True)
        before = facts_count()
        restore = True
        second = record('definition-v2.json', dev.register(2))
        assert second['revision'] != original_active['revision'] or second['digest'] != original_active['digest']
        def admission_idle():
            info = json.loads(nats('consumer', 'info', 'VALLE_ADMISSIONS', 'valled-admissions', '--json'))
            return info if info['num_pending'] == 0 and info['num_ack_pending'] == 0 else None
        admission_baseline = record('admission-replay.baseline.json',
                                  wait(admission_idle, 'the admission consumer to be idle', 120))
        nats('publish', outbox['subject'], '--jetstream', '--force-stdin', '--no-templates',
             data=json.dumps(outbox['envelope']).encode())
        def admitted_again():
            info = admission_idle()
            return info if info and info['ack_floor']['consumer_seq'] > admission_baseline['ack_floor']['consumer_seq'] else None
        record('admission-replay.consumer.json', wait(admitted_again, 'the repeated admission to be processed', 120))
        selections = int(dev.sql(f"SELECT count(*) FROM transform_job_selections WHERE world_id='{WORLD}' "
                                 f"AND idempotency_key='{selection['idempotency_key']}'"))
        pinned = json.loads(dev.sql(f"SELECT json_build_object('revision',revision,'digest',digest) "
                                    f"FROM transform_job_selections WHERE job_id='{fact_job}'"))
        assert selections == 1 and pinned == {'revision': selection['revision'], 'digest': selection['digest']}

        envelope = json.loads(dev.sql(f"SELECT payload FROM dispatch_outbox WHERE job_id='{fact_job}'"))
        subject = json.loads(dev.sql(f"SELECT to_json(subject) FROM dispatch_outbox WHERE job_id='{fact_job}'"))
        consumer = next(name for name in json.loads(nats('consumer', 'ls', 'VALLE_RUNS', '--json'))
                        if json.loads(nats('consumer', 'info', 'VALLE_RUNS', name, '--json'))['config'].get('filter_subject') == subject)
        idle = lambda: (lambda info: info if info['num_ack_pending'] == 0 and info['num_pending'] == 0 else None)(
            json.loads(nats('consumer', 'info', 'VALLE_RUNS', consumer, '--json')))
        baseline = wait(idle, 'the fact consumer to be idle', 120)
        nats('publish', subject, '--jetstream', '--force-stdin', '--no-templates', data=json.dumps(envelope).encode())
        def replayed():
            info = idle()
            return info if info and info['ack_floor']['consumer_seq'] > baseline['ack_floor']['consumer_seq'] else None
        record('work-replay.consumer.json', wait(replayed, 'the repeated fact delivery to be acknowledged', 180))
        after = facts_count()
        assert after == before, (before, after)
        # The repeated delivery returns the receipt-backed output: same batch.
        replay_batch = json.loads(dev.sql(f"""SELECT coalesce(json_agg(object_digest_hex), '[]'::json) FROM vroster_output_catalog
            WHERE execution_id='{run_id}' AND contract='fact-assertions-v1'""", 'vroster'))
        assert replay_batch == [stages['fact-assertions-v1']['object']['digest']['hex']]

        dev.execute(CONTROLLER, 'valled', 'transform', 'activate', '--transform-id', DEFINITION,
                    '--revision', str(original_active['revision']), '--tenant-id', 'local', '--space-id', 'facts-lab')
        restored = json.loads(dev.execute(CONTROLLER, 'valled', 'transform', 'show', '--transform-id', DEFINITION,
                                         '--tenant-id', 'local', '--space-id', 'facts-lab'))
        assert restored['revision'] == original_active['revision'] and restored['digest'] == original_active['digest']
        record('definition-restored.json', restored)
        restore = False
        report = {
            'passed': True, 'execution_id': run_id, 'trace_id': run_id, 'deployment_id': plan['deployment_id'],
            'source': {'url': capture['final_url'], 'status': capture['status'], 'content_type': capture['content_type'],
                       'observed_at': capture['observed_at'], 'sha256': source_sha256, 'bytes': len(pdf)},
            'objects': {contract: stage['object'] for contract, stage in stages.items()},
            'jobs': {contract: stage['source_job_id'] for contract, stage in stages.items()},
            'pages': len(text['pages']), 'usdot_mentions': mentions,
            'assertions': [{'fact_id': f['fact_id'], 'subject': f['subject'], 'predicate': f['predicate'],
                            'object': f['object'], 'review_status': f['review_status'],
                            'evidence': {k: f['evidence'][k] for k in ('evidence_ref', 'page', 'start', 'end', 'text')}}
                           for f in facts],
            'fact_admission': {'route': 'prose-to-facts', 'admission_subject': outbox['subject'],
                               'dispatch_id': selection['idempotency_key'], 'definition': DEFINITION,
                               'revision': selection['revision'], 'digest': selection['digest'], 'trail': trail},
            'replay': {'activated_revision_during_replay': second['revision'], 'admission_selections': selections,
                       'pinned_revision_after_replay': pinned['revision'], 'fact_rows_before': before,
                       'fact_rows_after': after, 'assertion_count': len(facts)},
            'active_revision_restored': original_active['revision'],
            'elapsed_seconds': round(time.monotonic() - started),
            'boundaries': ['operator tooling for the single target job; downstream stages ran automatically',
                           'assertions are unreviewed: the document mentions the identifier'],
        }
        print(json.dumps(record('proof.json', report), indent=2))
    except Exception as error:
        record('failure.json', {'passed': False, 'error': str(error), 'elapsed_seconds': round(time.monotonic() - started)})
        raise
    finally:
        if restore:
            dev.execute(CONTROLLER, 'valled', 'transform', 'activate', '--transform-id', DEFINITION,
                        '--revision', str(original_active['revision']), '--tenant-id', 'local', '--space-id', 'facts-lab')
        dev.execute(CONTROLLER, 'rm', '-rf', '--', remote)


def main():
    sys.dont_write_bytecode = True
    os.umask(0o077)
    STATE.mkdir(parents=True, exist_ok=True)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['images', 'deploy', 'prove'])
    command = parser.parse_args().command
    import fcntl
    with (STATE / 'operation.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        {'images': images, 'deploy': deploy, 'prove': prove}[command]()


if __name__ == '__main__':
    main()
