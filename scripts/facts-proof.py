"""A fresh deployed complaint -> observations -> pinned fact-definition proof.

The operator submits the document and fact stages separately. Vroster supplies
only the existing Vextract-to-Vprose handoff. This is not a Vux/MCP proof.
"""
import base64
from datetime import datetime, timezone
import json
import socket
import subprocess
import time
import urllib.error
import urllib.request
import uuid


def prove(dev):
    run_id='facts-proof-'+datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')+'-'+uuid.uuid4().hex[:8]
    directory=dev.STATE/'proofs'/run_id;directory.mkdir(parents=True)
    remote='/tmp/'+run_id
    dev.execute(dev.CONTROLLER,'mkdir','-p',remote)
    def save(name,value):dev.save(directory/name,value);return value
    def put(name,value):
        path=remote+'/'+name
        dev.execute(dev.CONTROLLER,'sh','-c','cat > "$1"','sh',path,data=json.dumps(value).encode())
        return path
    def schedule(name,work):
        return save(name,json.loads(dev.execute(dev.CONTROLLER,'valled','schedule','--file',put(name,work))))
    def wait(action,label):
        deadline=time.monotonic()+180
        while time.monotonic()<deadline:
            value=action()
            if value:return value
            time.sleep(2)
        raise RuntimeError('Timed out waiting for '+label)
    def catalog(execution,contract):
        assert all(c.isalnum() or c=='-' for c in execution+contract)
        query=f'''SELECT coalesce(json_agg(json_build_object('execution_id',execution_id,'source_job_id',source_job_id,
          'deployment_id',deployment_id,'contract',contract,'object',json_build_object(
          'store_id',object_store_id,'bucket',object_bucket,'object_key',object_key,'digest',json_build_object(
          'algorithm',object_digest_algo,'hex',object_digest_hex),'size_bytes',object_size_bytes,'media_type',object_media_type))), '[]'::json)
          FROM vroster_output_catalog WHERE execution_id='{execution}' AND contract='{contract}' AND scope_visibility='public';'''
        return json.loads(dev.sql(query,'vroster'))
    def verify(name,reference):
        path=put(name+'.ref.json',reference);target=remote+'/'+name+'.json'
        report=save(name+'.verify.json',json.loads(dev.execute(dev.CONTROLLER,'valled','dev-ingress','verify','--reference',path,'--save',target)))
        assert report['verified']
        return json.loads(dev.execute(dev.CONTROLLER,'cat',target))
    def nats(*command,data=None):
        return dev.execute(dev.CONTROLLER,'nats','--no-context','--server',f'nats://nats.{dev.NAMESPACE}.svc.cluster.local:4222',*command,data=data)
    def result(subject,job):
        try:
            message=json.loads(nats('stream','get','VALLE_COMMANDS','--last-for',subject,'--json'))
            body=json.loads(base64.b64decode(message['data']))
            if body.get('job_id')==job:return body
        except RuntimeError:pass
        dead_subject=subject.removesuffix('.commands')+'.runs.dead'
        try:
            message=json.loads(nats('stream','get','VALLE_RUN_DLQ','--last-for',dead_subject,'--json'))
        except RuntimeError:return None
        dead=json.loads(base64.b64decode(message['data']))
        envelope=json.loads(bytes(dead['payload']))
        if envelope.get('job',{}).get('id')==job:
            raise RuntimeError('Fact job rejected: '+str(dead.get('reason','unknown failure')))
        return None
    def facts_count():
        return int(dev.sql("SELECT count(*) FROM fact_assertions WHERE tenant_id='local' AND space_id='facts-lab'",dev.DATABASE))
    original_active=None
    restore_pending=False
    try:
        print('Running a fresh C.H. Robinson complaint through deployed extraction and prose services',flush=True)
        original=json.loads((dev.ROOT/'.local-k3s/ch-robinson/runs/chr-exec-20261009T222033Z/ingress.json').read_text())['typed_object_ref']
        checked=save('original.verify.json',json.loads(dev.execute(dev.CONTROLLER,'valled','dev-ingress','verify','--reference',put('original.ref.json',original))))
        assert checked['verified'] and checked['sha256']=='bafa91f91c16614dbf22f431f4e7c7617b334ac9205db7bfec526fda3e035f4e'
        source_work={'world_id':'ch-robinson-complaint','system_id':'vextract','execution_id':run_id+'-source','trace_id':run_id,
                     'idempotency_key':run_id+'-source','inputs':[original]}
        source_schedule=schedule('source.schedule.json',source_work)
        text=wait(lambda:catalog(source_schedule['execution_id'],'document-text-v1'),'document text')
        prose=wait(lambda:catalog(source_schedule['execution_id'],'prose-observations-v1'),'automatic prose routing')
        assert len(text)==len(prose)==1
        save('source.catalog.json',{'text':text[0],'prose':prose[0]})
        text_body=verify('document-text',text[0]['object']);assert text_body['extraction']['page_count']==66
        prose_body=verify('prose-observations',prose[0]['object'])
        expected={m['value'] for m in prose_body['mentions'] if m['type']=='USDOT'}
        assert {'4005857','3487141'}.issubset(expected)
        original_active=json.loads(dev.execute(dev.CONTROLLER,'valled','transform','show','--transform-id','document-mentions-usdot','--tenant-id','local','--space-id','facts-lab'))
        restore_pending=True
        first=save('definition-v1.json',dev.register(1))
        print('Scheduling the pinned fact definition against the committed prose object',flush=True)
        work={'world_id':'document-facts','system_id':'document_facts','execution_id':run_id+'-facts','trace_id':run_id,
              'idempotency_key':run_id+'-facts','transform_id':'document-mentions-usdot',
              'inputs':[{'contract':'prose-observations-v1','object':prose[0]['object']}]}
        scheduled=schedule('facts.schedule.json',work)
        subject=scheduled['subject'].removesuffix('.runs')+'.commands'
        completed=save('facts.result.json',wait(lambda:result(subject,scheduled['job_id']),'fact execution output'))
        output=completed['outputs'][0]
        batch=verify('fact-assertions',output['object'])
        assert batch['definition']['revision']==1 and batch['definition']['digest']['hex']==first['digest']
        assert {f['object'].removeprefix('usdot:') for f in batch['assertions']}==expected
        assert all(f['review_status']=='unreviewed' for f in batch['assertions'])
        for fact in batch['assertions']:
            evidence=fact['evidence']
            assert evidence['evidence_ref']==f"pdf:sha256:{checked['sha256']}#page={evidence['page']}"
            assert 1<=evidence['page']<=66
            assert text_body['canonical_text'][evidence['start']:evidence['end']]==evidence['text']
        before=facts_count()
        deployment=str(uuid.UUID(scheduled['subject'].split('.')[2]))
        def active_pods():
            return json.loads(dev.kc('get','pods','-l','valle.dev/deployment-id='+deployment,'-o','json'))['items']
        fact_pods=active_pods()
        old_uid=fact_pods[0]['metadata']['uid']
        fact_owner=next(owner['name'] for owner in fact_pods[0]['metadata']['ownerReferences'] if owner['kind']=='ReplicaSet')
        replica=json.loads(dev.kc('get','replicaset',fact_owner,'-o','json'))
        fact_deployment=next(owner['name'] for owner in replica['metadata']['ownerReferences'] if owner['kind']=='Deployment')
        dev.kc('rollout','restart','deployment/'+fact_deployment)
        dev.kc('rollout','status','deployment/'+fact_deployment,'--timeout=180s')
        def restarted():
            return next((p for p in active_pods() if p['metadata']['uid']!=old_uid and not p['metadata'].get('deletionTimestamp')
                and any(c['type']=='Ready' and c['status']=='True' for c in p.get('status',{}).get('conditions',[]))),None)
        restarted_pod=wait(restarted,'a ready fact pod with a new identity')
        save('service-restart.json',{'previous_pod_uid':old_uid,'new_pod_uid':restarted_pod['metadata']['uid']})
        # Moving activation must not rewrite the old job or its retry selection.
        second=save('definition-v2.json',dev.register(2))
        replay=schedule('facts.schedule-replay.json',work)
        assert replay['job_id']==scheduled['job_id']
        pinned=json.loads(dev.sql(f"SELECT json_build_object('revision',revision,'digest',digest) FROM transform_job_selections WHERE job_id='{scheduled['job_id']}'"))
        assert pinned['revision']==1 and pinned['digest']==first['digest']
        # Replay the real admitted work envelope through JetStream, bypassing
        # only broker deduplication, not worker/service authorization.
        envelope=json.loads(dev.sql(f"SELECT payload FROM dispatch_outbox WHERE job_id='{scheduled['job_id']}'"))
        names=json.loads(nats('consumer','ls','VALLE_RUNS','--json'))
        consumer=None
        for name in names:
            if deployment.replace('-','') not in name:continue
            info=json.loads(nats('consumer','info','VALLE_RUNS',name,'--json'))
            if info['config'].get('filter_subject')==scheduled['subject']:
                consumer=name;break
        assert consumer is not None
        def idle_consumer():
            info=json.loads(nats('consumer','info','VALLE_RUNS',consumer,'--json'))
            return info if info['num_ack_pending']==0 else None
        baseline=wait(idle_consumer,'acknowledgment of the first fact delivery')
        nats('publish',scheduled['subject'],'--jetstream','--force-stdin','--no-templates',data=json.dumps(envelope).encode())
        def replayed():
            info=json.loads(nats('consumer','info','VALLE_RUNS',consumer,'--json'))
            return info if info['ack_floor']['consumer_seq']>baseline['ack_floor']['consumer_seq'] and info['num_ack_pending']==0 else None
        save('broker-replay.json',wait(replayed,'acknowledgment of the repeated input delivery'))
        assert facts_count()==before
        print('Checking authenticated fact queries and exact source-page evidence',flush=True)
        # The admitted job's native target pins the deployment used for headers.
        pods=active_pods()
        pod=next(p for p in pods if not p['metadata'].get('deletionTimestamp') and any(c['type']=='Ready' and c['status']=='True' for c in p.get('status',{}).get('conditions',[])))
        pod_name=pod['metadata']['name'];deployment=pod['metadata']['labels']['valle.dev/deployment-id']
        token=dev.execute(pod_name,'sh','-c','cat "$SACT_AUTH_TOKEN_FILE"',container='service').decode().strip()
        with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
        forward=subprocess.Popen(['kubectl','--namespace',dev.NAMESPACE,'port-forward','pod/'+pod_name,f'{port}:8086','--address','127.0.0.1'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        def query(body,authorized=True):
            headers={'content-type':'application/json'}
            if authorized:headers.update({'authorization':'Bearer '+token,'x-valle-principal-id':'valle:vworker','x-valle-space-id':'valle:public','x-valle-deployment-id':deployment})
            request=urllib.request.Request(f'http://127.0.0.1:{port}/v1/facts/query',data=json.dumps(body).encode(),headers=headers)
            with urllib.request.urlopen(request,timeout=10) as response:return json.load(response)
        try:
            def ready():
                try:
                    with socket.create_connection(('127.0.0.1',port),timeout=.5):return True
                except OSError:return False
            wait(ready,'the local fact query connection')
            body={'binding_id':'document_facts','subject':None,'predicate':'mentions_identifier','after':None,'limit':100}
            queried=save('query.json',query(body))
            assert {f['fact_id'] for f in batch['assertions']}.issubset({f['fact_id'] for f in queried['facts']})
            try:query(body,authorized=False);raise AssertionError('Unauthenticated query succeeded')
            except urllib.error.HTTPError as error:assert error.code==401
            denied=True
        finally:forward.terminate();forward.wait(timeout=10)
        # New work resolves revision 2; the existing job remains on revision 1.
        new_work={**work,'execution_id':run_id+'-v2','idempotency_key':run_id+'-v2'}
        newer=schedule('facts-v2.schedule.json',new_work)
        new_result=save('facts-v2.result.json',wait(lambda:result(subject,newer['job_id']),'revision 2 fact output'))
        new_batch=verify('fact-assertions-v2',new_result['outputs'][0]['object'])
        assert new_batch['definition']['revision']==2 and new_batch['definition']['digest']['hex']==second['digest']
        assert {f['fact_id'] for f in new_batch['assertions']}.isdisjoint({f['fact_id'] for f in batch['assertions']})
        # Restore the operator's original active revision after the test.
        dev.execute(dev.CONTROLLER,'valled','transform','activate','--transform-id','document-mentions-usdot',
            '--revision',str(original_active['revision']),'--tenant-id','local','--space-id','facts-lab')
        restore_pending=False
        report={'passed':True,'execution_id':run_id,'fresh_complaint':True,'complaint_pages':66,
           'document_pipeline':'Valled -> NATS -> Vextract -> Vroster -> Vprose',
           'fact_pipeline':'operator submits committed prose ObjectRef -> Valled revision pin -> NATS -> Vworker -> Vtransform -> PostgreSQL assertion/receipt commit + immutable output',
           'initial_job_id':scheduled['job_id'],'fact_deployment_id':deployment,'assertions':len(batch['assertions']),
           'usdot_values':sorted(expected),'same_job_on_resubmission':True,'broker_replay_did_not_duplicate_facts':True,'replay_survived_service_restart':True,
           'old_job_kept_revision_1':True,'new_job_used_revision_2':True,'unauthenticated_query_denied':denied,
           'active_revision_restored':original_active['revision'],'fact_output':output['object'],
           'boundaries':['operator tooling, not Vux upload or Wallace MCP','document observations are unreviewed assertions','fact stage is explicitly scheduled; no automatic Vprose-to-fact route is claimed']}
        save('proof.json',report);print(json.dumps(report,indent=2))
    except Exception as error:
        save('failure.json',{'passed':False,'error':str(error)});raise
    finally:
        if restore_pending and original_active is not None:
            dev.execute(dev.CONTROLLER,'valled','transform','activate','--transform-id','document-mentions-usdot',
                '--revision',str(original_active['revision']),'--tenant-id','local','--space-id','facts-lab')
        dev.execute(dev.CONTROLLER,'rm','-rf','--',remote)
