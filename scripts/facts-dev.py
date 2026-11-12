#!/usr/bin/env python3
"""Development fact service: build images, deploy definitions/runtime, prove real work.

Uses the existing in-cluster controller and backing services. Secrets stay in
0600 state files or Kubernetes Secrets; no database URLs come from jobs.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit, urlunsplit, quote

ROOT = Path(__file__).resolve().parents[1]
SACT = ROOT.parent / 'sact'
STATE = ROOT / '.local-k3s' / 'facts'
NAMESPACE = 'valle-dev'
DATABASE = 'valle_fact_ledger'
CONTROLLER = 'deployment/valle-valled'


def run(command, data=None, cwd=None, timeout=300):
    result = subprocess.run(command, input=data, cwd=cwd, capture_output=True, timeout=timeout)
    if result.returncode:
        # Commands can carry protected resource configuration on stdin. Keep
        # that and arbitrary backend dumps out of ordinary operator output.
        STATE.mkdir(parents=True,exist_ok=True)
        log=STATE/'failed-command.log';log.write_bytes(result.stdout+b'\n'+result.stderr);log.chmod(0o600)
        raise RuntimeError(f'{command[0]} {command[1] if len(command)>1 else ""} failed; inspect .local-k3s/facts/failed-command.log')
    return result.stdout


def kc(*command, data=None):
    return run(['kubectl', '--namespace', NAMESPACE, '--request-timeout=20s', *command], data=data)


def execute(target, *command, data=None, container=None):
    return kc('exec', *(['-i'] if data is not None else []), target,
              *(['-c',container] if container else []), '--', *command, data=data)


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2)+'\n')
    path.chmod(0o600)


def remote_json(name, value):
    # Fixed generated names only. The operator never supplies a remote path.
    assert re.fullmatch(r'[a-z0-9-]+\.json', name)
    path='/tmp/facts-'+name
    execute(CONTROLLER, 'sh','-c','cat > "$1"','sh',path, data=json.dumps(value).encode())
    return path


def sql(query, database='valle'):
    return execute('postgres-0','psql','-X','-U','valle','-d',database,
                   '-v','ON_ERROR_STOP=1','-tA','-f','-',data=query.encode()).decode().strip()


def apply(document):
    return kc('apply','-f','-',data=json.dumps(document).encode())


def package(binary_paths, repository, entrypoint):
    with tempfile.TemporaryDirectory(prefix='valle-facts-image-') as folder:
        context=Path(folder); rootfs=context/'rootfs';rootfs.mkdir()
        copies=[]
        for name,binary in binary_paths.items():
            target=context/name
            run(['strip','-o',str(target),str(binary)])
            target.chmod(0o755);copies.append(name)
            dependencies=subprocess.run(['ldd',str(binary)],capture_output=True,text=True)
            for dependency in re.findall(r'(/[^\s()]+)',dependencies.stdout):
                source=Path(dependency)
                if source.is_file():
                    dest=rootfs/source.relative_to('/');dest.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(source,dest)
        certs=rootfs/'etc/ssl/certs/ca-certificates.crt';certs.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile('/etc/ssl/certs/ca-certificates.crt',certs)
        for path in [rootfs,*rootfs.rglob('*')]:
            path.chmod(0o755 if path.is_dir() or path.name.startswith('ld-') else 0o644)
        (context/'Containerfile').write_text('FROM docker.io/library/debian:trixie-slim\nUSER 0\nCOPY rootfs/ /\n'
            +'COPY '+' '.join(copies)+' /usr/local/bin/\nENV LD_LIBRARY_PATH=/lib64 HOME=/tmp\n'
            +f'USER 10001:10001\nRUN /usr/local/bin/{entrypoint} --help >/dev/null\n'
            +f'ENTRYPOINT ["/usr/local/bin/{entrypoint}"]\n')
        tag=f'localhost:5000/{repository}:facts-dev'
        run(['podman','build','--pull=never','--network=none','-q','-t',tag,str(context)])
        digest=context/'digest'
        run(['podman','push','-q','--tls-verify=false','--digestfile',str(digest),tag])
        return f'localhost:5000/{repository}@{digest.read_text().strip()}'


def images():
    print('Building the resident fact runtime and controller',flush=True)
    run(['cargo','build','--offline','--locked','-p','vtransform'],cwd=SACT,timeout=1200)
    run(['cargo','build','--offline','--locked','-p','valled','-p','vroster'],cwd=ROOT,timeout=1200)
    run(['podman','start','valle-dev-registry'])
    result={'facts':package({'vtransform':SACT/'target/debug/vtransform'},'sact/vtransform','vtransform'),
            'control':package({'valled':ROOT/'target/debug/valled','vroster':ROOT/'target/debug/vroster',
                               'kubectl':Path(shutil.which('kubectl')),'nats':Path(shutil.which('nats'))},'valle/control','valled')}
    save(STATE/'images.json',result)
    print(json.dumps(result,indent=2))


def credentials():
    path=STATE/'private.json'
    if path.exists():return json.loads(path.read_text())
    for role in ['valle_fact_writer','valle_fact_catalog']:
        if sql(f"SELECT 1 FROM pg_roles WHERE rolname='{role}'"):
            raise RuntimeError('Fact role already exists without this launcher state; review ownership before proceeding')
    if sql(f"SELECT 1 FROM pg_database WHERE datname='{DATABASE}'"):
        raise RuntimeError('Fact database already exists without this launcher state; review ownership before proceeding')
    value={'writer_password':secrets.token_hex(24),'catalog_password':secrets.token_hex(24)}
    save(path,value);return value


def provision(image, credentials):
    print('Provisioning the fact ledger and limited runtime/catalog roles',flush=True)
    for role,key in [('valle_fact_writer','writer_password'),('valle_fact_catalog','catalog_password')]:
        if not sql(f"SELECT 1 FROM pg_roles WHERE rolname='{role}'"):
            sql(f"CREATE ROLE {role} LOGIN PASSWORD '{credentials[key]}'")
    if not sql(f"SELECT 1 FROM pg_database WHERE datname='{DATABASE}'"):sql('CREATE DATABASE '+DATABASE)
    sql('GRANT SELECT ON transform_revisions,transform_active_revisions,transform_catalog_generations TO valle_fact_catalog')
    secret=json.loads(kc('get','secret','valle-valled-env','-o','json'))
    admin=base64.b64decode(secret['data']['DATABASE_URL']).decode();parts=urlsplit(admin)
    host=parts.hostname;port=parts.port or 5432
    urls={
      'fact-ledger':f'postgres://valle_fact_writer:{quote(credentials["writer_password"],safe="")}@{host}:{port}/{DATABASE}',
      'transform-catalog':f'postgres://valle_fact_catalog:{quote(credentials["catalog_password"],safe="")}@{host}:{port}{parts.path}',
    }
    resources_doc=json.loads(base64.b64decode(json.loads(kc('get','secret','valle-valled-resources','-o','json'))['data']['service-resources.json']))
    minio=next(x['resource'] for entries in resources_doc['components'].values() for x in entries if x['resource_alias']=='minio-primary')
    existing=resources_doc['components'].setdefault('valle:vtransform',[])
    existing[:]=[x for x in existing if x['resource_alias']!='minio-primary']
    existing.append({'resource_alias':'minio-primary','resource_id':'minio-primary','resource':minio})
    config=json.loads((SACT/'runners/vtransform/facts/config.json').read_text())
    migration_resources={
      'minio-primary.json':json.dumps(minio),
      'transform-catalog.json':json.dumps({'schema_version':1,'resource_id':'transform-catalog','kind':'postgres','url':urls['transform-catalog']}),
      'fact-ledger.json':json.dumps({'schema_version':1,'resource_id':'fact-ledger','kind':'postgres','url':urlunsplit(parts._replace(path='/'+DATABASE))}),
    }
    labels={'app.kubernetes.io/managed-by':'valle-bootstrap','app.kubernetes.io/part-of':'valle-facts'}
    migration='valle-facts-migrate'
    apply({'apiVersion':'v1','kind':'Secret','metadata':{'name':migration,'namespace':NAMESPACE,'labels':labels},'stringData':migration_resources})
    apply({'apiVersion':'v1','kind':'ConfigMap','metadata':{'name':migration,'namespace':NAMESPACE,'labels':labels},'data':{'service.json':json.dumps(config)}})
    kc('delete','pod',migration,'--ignore-not-found=true','--wait=true')
    try:
        apply({'apiVersion':'v1','kind':'Pod','metadata':{'name':migration,'namespace':NAMESPACE,'labels':labels},
          'spec':{'restartPolicy':'Never','automountServiceAccountToken':False,
            'securityContext':{'runAsUser':10001,'runAsGroup':10001,'fsGroup':10001,'runAsNonRoot':True},
            'containers':[{'name':'migrate','image':image,'command':['vtransform','migrate-facts','--config','/etc/facts/config/service.json','--resources','/etc/facts/resources'],
              'volumeMounts':[{'name':'config','mountPath':'/etc/facts/config','readOnly':True},{'name':'resources','mountPath':'/etc/facts/resources','readOnly':True}]}],
            'volumes':[{'name':'config','configMap':{'name':migration}},{'name':'resources','secret':{'secretName':migration,'defaultMode':0o440}}]}})
        deadline=time.monotonic()+180
        while time.monotonic()<deadline:
            phase=kc('get','pod',migration,'-o','jsonpath={.status.phase}').decode()
            if phase=='Succeeded':break
            if phase=='Failed':
                log=STATE/'migration.log';log.write_bytes(kc('logs',migration));log.chmod(0o600)
                raise RuntimeError('Fact schema migration failed; inspect .local-k3s/facts/migration.log')
            time.sleep(2)
        else:raise RuntimeError('Fact schema migration timed out')
    finally:
        kc('delete','pod,secret,configmap',migration,'--ignore-not-found=true','--wait=false')
    sql('GRANT SELECT,INSERT ON fact_assertions,fact_execution_receipts TO valle_fact_writer',DATABASE)
    for alias,url in urls.items():
        existing[:]=[x for x in existing if x['resource_alias']!=alias]
        existing.append({'resource_alias':alias,'resource_id':alias,'resource':{'schema_version':1,'resource_id':alias,'kind':'postgres','url':url}})
    return resources_doc


def upload_schema(version='0.1.0'):
    source=SACT/'schemas/vtransform-facts-0.1.0.config.schema.json';data=source.read_bytes()
    path='/tmp/facts-service-schema.json'
    execute(CONTROLLER,'sh','-c','cat > "$1"','sh',path,data=data)
    try:
        return json.loads(execute(CONTROLLER,'valled','dev-ingress','upload','--file',path,'--expect-sha256',hashlib.sha256(data).hexdigest(),
          '--bucket','valle-components','--prefix',f'schemas/vtransform-facts/{version}','--extension','.json','--media-type','application/schema+json','--contract','service-config-schema'))['typed_object_ref']['object']
    finally:execute(CONTROLLER,'rm','-f',path)


def descriptor(image, schema):
    repository,digest=image.split('@sha256:')
    ports=lambda c,required:[{'name':c,'label':c,'description':'','contract':c,'required':required,'multiple':False}]
    return {'service_id':'valle:vtransform','version':'0.1.0','image':{'repository':repository,'digest':{'algorithm':'sha256','hex':digest}},
      'startup':{'executable':'/usr/local/bin/vtransform','arguments':['serve']},
      'http':{'port':8086,'liveness_path':'/health/live','readiness_path':'/health/ready'},'configuration_schema':schema,
      'required_resources':['minio','postgres'],'accepts':['prose-observations-v1'],'emits':['fact-assertions-v1'],
      'catalog':{'reference':'catalog/fact-blueprints','display_name':'Fact blueprints','description':'Versioned source-backed fact assertions with durable replay receipts.',
        'kind':'service','execution_mode':'resident','role':'fact-compiler','default_pool':'facts','inputs':ports('prose-observations-v1',True),'outputs':ports('fact-assertions-v1',False),'configuration':[],'tags':['facts']}}


def register(revision=1):
    definition=json.loads((SACT/'runners/vtransform/facts/document-mentions-usdot.json').read_text())
    definition['revision']=revision
    path='/tmp/facts-definition.json'
    source=(SACT/'runners/vtransform/facts/document-mentions-usdot.json').read_bytes()
    data=source if revision==json.loads(source)['revision'] else json.dumps(definition).encode()
    execute(CONTROLLER,'sh','-c','cat > "$1"','sh',path,data=data)
    try:return json.loads(execute(CONTROLLER,'valled','transform','register','--file',path,'--tenant-id','local','--space-id','facts-lab','--activate'))
    finally:execute(CONTROLLER,'rm','-f',path)


def deploy():
    image=json.loads((STATE/'images.json').read_text())
    credentials_value=credentials()
    resources=provision(image['facts'],credentials_value)
    native=descriptor(image['facts'],upload_schema())
    config=json.loads(kc('get','configmap','valle-valled-env','-o','json'))
    descriptors=json.loads(config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'])
    descriptors=[x for x in descriptors if (x['service_id'], x['version'])
                 != (native['service_id'], native['version'])]+[native]
    config['data']['VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON']=json.dumps(descriptors)
    secret=json.loads(kc('get','secret','valle-valled-resources','-o','json'))
    # Retain a private recovery snapshot before changing the existing controller.
    if not (STATE/'controller-before.json').exists():
        save(STATE/'controller-before.json',{'deployment':json.loads(kc('get',CONTROLLER,'-o','json')),
             'config':json.loads(kc('get','configmap','valle-valled-env','-o','json')),'resources':secret})
    secret['data']['service-resources.json']=base64.b64encode(json.dumps(resources).encode()).decode()
    apply(config);apply(secret)
    revision=hashlib.sha256(json.dumps([descriptors,resources],sort_keys=True).encode()).hexdigest()
    patch={'spec':{'template':{'metadata':{'annotations':{'valle.dev/facts-config-digest':revision}},
       'spec':{'containers':[{'name':'valle-valled','image':image['control']}]}}}}
    print('Updating the existing controller with the fact descriptor and resources',flush=True)
    kc('patch',CONTROLLER,'--type=strategic','-p',json.dumps(patch))
    kc('rollout','status',CONTROLLER,'--timeout=180s')
    save(STATE/'definition.json',register())
    source=(ROOT/'crates/valled/examples/fact-blueprints/document-facts.val').read_bytes()
    path='/tmp/facts-world.val';execute(CONTROLLER,'sh','-c','cat > "$1"','sh',path,data=source)
    try:
        key='facts-world-'+hashlib.sha256(source+json.dumps(native,sort_keys=True).encode()).hexdigest()[:24]
        submitted=json.loads(execute(CONTROLLER,'valled','submit','--file',path,'--idempotency-key',key,'--wait-seconds','180'))
    finally:execute(CONTROLLER,'rm','-f',path)
    save(STATE/'submission.json',submitted)
    if submitted.get('wait',{}).get('result',{}).get('status')!='compiled':raise RuntimeError('Fact world did not activate; inspect saved submission')
    print(json.dumps({'definition':json.loads((STATE/'definition.json').read_text()),'submission':submitted},indent=2))


def install_fact_descriptor(native, control_image):
    config = json.loads(kc('get', 'configmap', 'valle-valled-env', '-o', 'json'))
    key = 'VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON'
    descriptors = json.loads(config['data'][key])
    descriptors = [
        entry for entry in descriptors
        if (entry['service_id'], entry['version']) != (native['service_id'], native['version'])
    ] + [native]
    kc('patch', 'configmap', 'valle-valled-env', '--type=merge', '-p', json.dumps({
        'metadata': {'resourceVersion': config['metadata']['resourceVersion']},
        'data': {key: json.dumps(descriptors)},
    }))
    revision = hashlib.sha256(json.dumps(native, sort_keys=True).encode()).hexdigest()
    kc('patch', CONTROLLER, '--type=strategic', '-p', json.dumps({'spec': {'template': {
        'metadata': {'annotations': {'valle.dev/facts-extension-config-digest': revision}},
        'spec': {'containers': [{'name': 'valle-valled', 'image': control_image}]},
    }}}))
    kc('rollout', 'status', CONTROLLER, '--timeout=180s')
    return revision


def deploy_texas():
    """Install a versioned two-input binding alongside the existing fact world."""
    images = json.loads((STATE / 'images.json').read_text())
    native = descriptor(images['facts'], upload_schema('0.2.0'))
    native['version'] = '0.2.0'
    native['accepts'] = ['document-text-v1', 'target-capture-v1']
    native['catalog']['reference'] = 'catalog/document-label-facts'
    native['catalog']['display_name'] = 'Document label facts'
    native['catalog']['inputs'] = [
        {'name': contract, 'label': contract, 'description': '', 'contract': contract,
         'required': True, 'multiple': False}
        for contract in native['accepts']
    ]
    revision = install_fact_descriptor(native, images['control'])
    definition = SACT / 'runners/vtransform/facts/tec-coh-contribution-balance.json'
    definition_path = '/tmp/texas-facts-definition.json'
    world_path = '/tmp/texas-facts-world.val'
    world = (ROOT / 'crates/valled/examples/fact-blueprints/texas-filing-facts.val').read_bytes()
    try:
        execute(CONTROLLER, 'sh', '-c', 'cat > "$1"', 'sh', definition_path, data=definition.read_bytes())
        registered = json.loads(execute(CONTROLLER, 'valled', 'transform', 'register',
            '--file', definition_path, '--tenant-id', 'local', '--space-id', 'texas-facts', '--activate'))
        save(STATE / 'texas-definition.json', registered)
        execute(CONTROLLER, 'sh', '-c', 'cat > "$1"', 'sh', world_path, data=world)
        key = 'texas-facts-' + hashlib.sha256(world + revision.encode()).hexdigest()[:24]
        submission = json.loads(execute(CONTROLLER, 'valled', 'submit', '--file', world_path,
            '--idempotency-key', key, '--wait-seconds', '180'))
        save(STATE / 'texas-submission.json', submission)
        if submission.get('wait', {}).get('result', {}).get('status') != 'compiled':
            raise RuntimeError('Texas fact world did not activate; inspect texas-submission.json')
        print(json.dumps({'definition': registered, 'submission': submission}, indent=2))
    finally:
        execute(CONTROLLER, 'rm', '-f', definition_path, world_path)


def deploy_query():
    """Upgrade the standalone document-facts reader on the prepared dev stack."""
    images = json.loads((STATE / 'images.json').read_text())
    # Apply the ledger migration with the existing bootstrap job and role.
    # The existing service resources are already installed.
    provision(images['facts'], credentials())
    native = descriptor(images['facts'], upload_schema('0.1.1'))
    native['version'] = '0.1.1'
    revision = install_fact_descriptor(native, images['control'])
    source = (ROOT / 'crates/valled/examples/fact-blueprints/document-facts.val').read_bytes()
    original = b'uses: valle:vtransform@0.1.0'
    if source.count(original) != 1:
        raise RuntimeError('Unexpected document-facts example service version')
    world = source.replace(original, b'uses: valle:vtransform@0.1.1')
    path = '/tmp/facts-query-world.val'
    try:
        execute(CONTROLLER, 'sh', '-c', 'cat > "$1"', 'sh', path, data=world)
        key = 'facts-query-' + hashlib.sha256(world + revision.encode()).hexdigest()[:24]
        submission = json.loads(execute(CONTROLLER, 'valled', 'submit', '--file', path,
            '--idempotency-key', key, '--wait-seconds', '180'))
        if submission.get('wait', {}).get('result', {}).get('status') != 'compiled':
            raise RuntimeError('Query-capable document-facts world did not activate')
        save(STATE / 'query-submission.json', submission)
        print(json.dumps(submission, indent=2))
    finally:
        execute(CONTROLLER, 'rm', '-f', path)


def main():
    sys.dont_write_bytecode=True
    os.umask(0o077);STATE.mkdir(parents=True,exist_ok=True)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command',choices=['images','deploy','prove','deploy-texas','deploy-query'])
    args=parser.parse_args()
    import fcntl
    with (STATE/'operation.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        if args.command=='images':images()
        elif args.command=='deploy':deploy()
        elif args.command=='deploy-texas':deploy_texas()
        elif args.command=='deploy-query':deploy_query()
        else:
            import importlib.util
            spec=importlib.util.spec_from_file_location('facts_proof',ROOT/'scripts/facts-proof.py')
            proof=importlib.util.module_from_spec(spec);spec.loader.exec_module(proof);proof.prove(sys.modules[__name__])

if __name__=='__main__':main()
