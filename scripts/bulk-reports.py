#!/usr/bin/env python3
"""Bounded development bulk PDF ingestion through the existing Valle control plane.

The local SQLite journal records provenance and recovery checkpoints; evidence
and extracted text remain immutable objects in Valle's existing object store.
No fetching, deployment, model invocation or credentials are hidden in this tool.
"""
import argparse
import base64
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import time

MAX_PDF = 16 * 1024 * 1024


class TerminalFailure(Exception):
    pass


def page_texts(document):
    """Resolve the deployed page spans without inventing text for blank pages."""
    canonical = document.get('canonical_text')
    pages = document.get('pages')
    if not isinstance(canonical, str) or not isinstance(pages, list) or not pages:
        raise ValueError('Expected canonical_text and page spans')
    if document.get('extraction', {}).get('page_count') != len(pages):
        raise ValueError('Inconsistent extraction page count')
    output = []
    previous = 0
    digest = document.get('source', {}).get('sha256')
    for number, page in enumerate(pages, 1):
        start, end = page.get('start'), page.get('end')
        if (type(start) is not int or type(end) is not int or page.get('page') != number
                or not previous <= start <= end <= len(canonical)
                or page.get('evidence_ref') != f'pdf:sha256:{digest}#page={number}'):
            raise ValueError('Invalid source page span or evidence reference')
        output.append({**page, 'text': canonical[start:end]})
        previous = end
    return output


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def encoded(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True).encode()


def immutable(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        if path.read_bytes() != data:
            raise ValueError(f"Immutable local object changed: {path.name}")
        return
    temporary = path.with_name(path.name + '.pending')
    with temporary.open('wb') as output:
        output.write(data)
        output.flush()
        os.fsync(output.fileno())
    os.replace(temporary, path)
    descriptor = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def load_manifest(path):
    raw = path.read_bytes()
    if len(raw) > 1024 * 1024:
        raise ValueError('Manifest exceeds 1 MiB')
    manifest = json.loads(raw)
    if manifest.get('schema_version') != 1:
        raise ValueError('Expected manifest schema_version 1')
    collection = manifest.get('collection_id', '')
    if not isinstance(collection, str) or not re.fullmatch(r'[a-z0-9][a-z0-9_-]{0,79}', collection):
        raise ValueError('Invalid collection_id')
    reports = manifest.get('reports')
    if not isinstance(reports, list) or not 1 <= len(reports) <= 100:
        raise ValueError('A batch must contain 1–100 reports')
    seen = set()
    items = []
    # Validate the entire batch before any remote writes. Snapshot each source
    # later and validate again, so a changed file cannot replace reviewed bytes.
    for report in reports:
        for name in ('source_id', 'title', 'url', 'path', 'sha256'):
            if not isinstance(report.get(name), str) or not report[name].strip():
                raise ValueError(f'Report requires {name}')
        if report['source_id'] in seen:
            raise ValueError('Duplicate source_id in manifest')
        seen.add(report['source_id'])
        if not report['url'].startswith(('https://', 'http://')):
            raise ValueError('Source url must record an HTTP(S) provenance URL')
        if not re.fullmatch(r'[0-9a-f]{64}', report['sha256']):
            raise ValueError('Expected lowercase SHA-256')
        source = (path.parent / report['path']).resolve()
        read_pdf(source, report['sha256'])
        items.append((report, source))
    return manifest, raw, items


def read_pdf(path, digest):
    if not path.is_file() or not 0 < path.stat().st_size <= MAX_PDF:
        raise ValueError('PDF must be a regular file of at most 16 MiB')
    data = path.read_bytes()
    if len(data) > MAX_PDF or not data.startswith(b'%PDF-') or sha256(data) != digest:
        raise ValueError(f'PDF signature or SHA-256 mismatch: {path.name}')
    return data


def database(state):
    connection = sqlite3.connect(state / 'journal.sqlite3')
    connection.row_factory = sqlite3.Row
    connection.executescript('''
        PRAGMA journal_mode=WAL;
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS sources (
            collection TEXT NOT NULL, source_id TEXT NOT NULL, sha256 TEXT NOT NULL,
            metadata TEXT NOT NULL, PRIMARY KEY(collection, source_id, sha256));
        CREATE TABLE IF NOT EXISTS runs (
            sha256 TEXT NOT NULL, deployment TEXT NOT NULL, world TEXT NOT NULL,
            ingest TEXT, schedule TEXT, catalog TEXT, text_sha256 TEXT,
            status TEXT NOT NULL DEFAULT 'pending', error TEXT,
            PRIMARY KEY(sha256, deployment));
        CREATE TABLE IF NOT EXISTS manifests (
            sha256 TEXT PRIMARY KEY, reference TEXT NOT NULL);
    ''')
    return connection


class Backend:
    def __init__(self, namespace, world, timeout):
        self.namespace, self.world, self.timeout = namespace, world, timeout
        self.controller = 'deployment/valle-valled'

    def execute(self, target, *command, data=None):
        result = subprocess.run(
            ['kubectl', '--namespace', self.namespace, '--request-timeout=20s',
             'exec', *(['-i'] if data is not None else []), target, '--', *command],
            input=data, capture_output=True, timeout=75)
        if result.returncode:
            # Do not copy remote environment/error dumps into the journal.
            raise RuntimeError(f'Valle backend command failed ({command[0]}); inspect local cluster diagnostics')
        return result.stdout

    def plan(self):
        return json.loads(self.execute(self.controller, 'valled', 'workflow-plan', '--world-id', self.world))

    @contextmanager
    def temporary(self):
        directory = self.execute(self.controller, 'mktemp', '-d', '/tmp/valle-bulk.XXXXXXXX').decode().strip()
        if not re.fullmatch(r'/tmp/valle-bulk\.[A-Za-z0-9]{8}', directory):
            raise RuntimeError('Invalid backend temporary directory')
        try:
            yield directory
        finally:
            self.execute(self.controller, 'rm', '-rf', '--', directory)

    def put(self, directory, name, data):
        path = directory + '/' + name
        self.execute(self.controller, 'sh', '-c', 'cat > "$1"', 'sh', path, data=data)
        return path

    def upload(self, data, contract, media_type, extension, prefix):
        with self.temporary() as directory:
            path = self.put(directory, 'input' + extension, data)
            return json.loads(self.execute(self.controller, 'valled', 'dev-ingress', 'upload',
                '--file', path, '--expect-sha256', sha256(data), '--bucket', 'valle-evidence',
                '--prefix', prefix, '--extension', extension, '--media-type', media_type, '--contract', contract))

    def schedule(self, work):
        with self.temporary() as directory:
            path = self.put(directory, 'work.json', encoded(work))
            return json.loads(self.execute(self.controller, 'valled', 'schedule', '--file', path))

    def output(self, execution, deployment):
        # The values are generated identities, never source metadata or model SQL.
        if not re.fullmatch(r'[A-Za-z0-9_-]{1,120}', execution):
            raise ValueError('Invalid execution identity')
        if not re.fullmatch(r'[a-f0-9-]{36}', deployment):
            raise ValueError('Invalid deployment identity')
        query = f'''SELECT coalesce(json_agg(json_build_object(
            'deployment_id', deployment_id, 'source_job_id', source_job_id,
            'execution_id', execution_id, 'trace_id', trace_id, 'contract', contract,
            'object', json_build_object('store_id', object_store_id, 'bucket', object_bucket,
                'object_key', object_key, 'digest', json_build_object('algorithm', object_digest_algo,
                'hex', object_digest_hex), 'size_bytes', object_size_bytes, 'media_type', object_media_type)
            )), '[]'::json) FROM vroster_output_catalog
            WHERE execution_id = '{execution}' AND deployment_id = '{deployment}'
            AND contract = 'document-text-v1' AND scope_visibility = 'public';'''
        return json.loads(self.execute('postgres-0', 'psql', '-X', '-U', 'valle', '-d', 'vroster',
                                      '-v', 'ON_ERROR_STOP=1', '-tA', data=query.encode()))

    def verified(self, reference):
        with self.temporary() as directory:
            path = self.put(directory, 'reference.json', encoded(reference))
            destination = directory + '/verified.json'
            report = json.loads(self.execute(self.controller, 'valled', 'dev-ingress', 'verify',
                                             '--reference', path, '--save', destination))
            body = self.execute(self.controller, 'cat', destination)
            if not report.get('verified') or sha256(body) != report['sha256']:
                raise ValueError('Retrieved bytes failed verification')
            return body

    def failure(self, job, deployment):
        # Best-effort recent terminal failure detection. Match the embedded
        # job identity; another job's failure must never mark this report failed.
        subject = f'valle.deployments.{deployment.replace("-", "")}.runners.vextract.runs.dead'
        command = ['kubectl', '--namespace', self.namespace, '--request-timeout=20s', 'exec',
            self.controller, '--', 'nats', '--no-context', '--server',
            f'nats://nats.{self.namespace}.svc.cluster.local:4222', 'stream', 'get',
            'VALLE_RUN_DLQ', '--last-for', subject, '--json']
        response = subprocess.run(command, capture_output=True, timeout=30)
        if response.returncode:
            return None
        message = json.loads(response.stdout)
        dead = json.loads(base64.b64decode(message['data']))
        work = json.loads(bytes(dead['payload']))
        if work.get('job', {}).get('id') == job:
            return str(dead.get('reason', 'Terminal worker failure'))[:4096]
        return None


def ingest(manifest_path, state, backend):
    manifest, raw, items = load_manifest(manifest_path)
    state.mkdir(parents=True, exist_ok=True)
    with (state / 'ingest.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        db = database(state)
        try:
            plan = backend.plan()
            deployment = plan['deployment_id']
            manifest_digest = sha256(raw)
            immutable(state / 'manifests' / (manifest_digest + '.json'), raw)
            if not db.execute('SELECT 1 FROM manifests WHERE sha256=?', (manifest_digest,)).fetchone():
                uploaded = backend.upload(raw, 'bulk-source-manifest-v1', 'application/json', '.json', 'bulk-metadata')
                db.execute('INSERT INTO manifests VALUES (?,?)', (manifest_digest, json.dumps(uploaded)))
                db.commit()
            failures = []
            for metadata, source in items:
                digest = metadata['sha256']
                key = (digest, deployment)
                data = read_pdf(source, digest)
                immutable(state / 'originals' / (digest + '.pdf'), data)
                # Preserve each source's metadata version, including provenance
                # for identical bytes published under different source IDs.
                old = db.execute('SELECT metadata FROM sources WHERE collection=? AND source_id=? AND sha256=?',
                    (manifest['collection_id'], metadata['source_id'], digest)).fetchone()
                if old and json.loads(old['metadata']) != metadata:
                    raise ValueError('Source metadata changed; use a new source_id for revised attribution')
                db.execute('INSERT OR IGNORE INTO sources VALUES (?,?,?,?)',
                    (manifest['collection_id'], metadata['source_id'], digest, json.dumps(metadata)))
                db.execute('INSERT OR IGNORE INTO runs (sha256,deployment,world) VALUES (?,?,?)',
                    (*key, backend.world))
                db.commit()
                try:
                    row = db.execute('SELECT * FROM runs WHERE sha256=? AND deployment=?', key).fetchone()
                    if row['status'] in ('completed', 'needs_ocr', 'rejected'):
                        if row['text_sha256']:
                            local = state / 'text' / deployment / (digest + '.json')
                            if sha256(local.read_bytes()) != row['text_sha256']:
                                raise ValueError('Local extracted text changed')
                        continue
                    if not row['ingest']:
                        uploaded = backend.upload(data, 'document.pdf', 'application/pdf', '.pdf', 'sources')
                        db.execute('UPDATE runs SET ingest=? WHERE sha256=? AND deployment=?', (json.dumps(uploaded), *key))
                        db.commit()
                    else:
                        uploaded = json.loads(row['ingest'])
                    # Replay after a lost response uses the same deterministic key.
                    identity = 'bulk-' + sha256(encoded([deployment, digest]))
                    work = dict(world_id=backend.world, system_id='vextract', execution_id=identity,
                                trace_id=identity, idempotency_key=identity, inputs=[uploaded['typed_object_ref']])
                    if backend.plan() != plan:
                        raise RuntimeError('Active workflow changed; stop and review the new deployment')
                    scheduled = backend.schedule(work)
                    db.execute('UPDATE runs SET schedule=?,status=\'scheduled\',error=NULL WHERE sha256=? AND deployment=?',
                               (json.dumps(scheduled), *key))
                    db.commit()
                    deadline = time.monotonic() + backend.timeout
                    while True:
                        records = backend.output(scheduled['execution_id'], deployment)
                        if records:
                            break
                        failed = backend.failure(scheduled['job_id'], deployment)
                        if failed:
                            raise TerminalFailure(failed)
                        if time.monotonic() >= deadline:
                            raise TimeoutError('No committed text output before deadline; rerun to resume')
                        time.sleep(2)
                    if len(records) != 1 or records[0]['source_job_id'] != scheduled['job_id']:
                        raise ValueError('Expected exactly one text output from the scheduled job')
                    body = backend.verified(records[0]['object'])
                    text = json.loads(body)
                    if text.get('source', {}).get('sha256') != digest:
                        raise ValueError('Output is not the deployed document-text-v1 source/page shape')
                    pages = page_texts(text)
                    status = 'completed' if any(p['text'].strip() for p in pages) else 'needs_ocr'
                    immutable(state / 'text' / deployment / (digest + '.json'), body)
                    db.execute('UPDATE runs SET catalog=?,text_sha256=?,status=?,error=NULL WHERE sha256=? AND deployment=?',
                               (json.dumps(records[0]), sha256(body), status, *key))
                    db.commit()
                except Exception as error:
                    status = ('needs_ocr' if 'ocr_required' in str(error) else 'rejected') if isinstance(error, TerminalFailure) else 'failed'
                    db.execute('UPDATE runs SET status=?,error=? WHERE sha256=? AND deployment=?',
                               (status, str(error), *key))
                    db.commit()
                    failures.append({'source_id': metadata['source_id'], 'error': str(error)})
            return {'collection_id': manifest['collection_id'], 'deployment_id': deployment,
                    'counts': counts(db), 'failures': failures}
        finally:
            db.close()


def counts(db):
    return {'sources': db.execute('SELECT count(*) FROM sources').fetchone()[0],
            'artifacts': db.execute('SELECT count(DISTINCT sha256) FROM sources').fetchone()[0],
            'runs': {r[0]: r[1] for r in db.execute('SELECT status,count(*) FROM runs GROUP BY status')}}


def evidence_packet(state, collection, deployment, query='', page_limit=4):
    # This deliberately reads only this operator-selected local journal. It is
    # an explicit handoff artifact, not a new MCP or production evidence API.
    if not re.fullmatch(r'[a-f0-9-]{36}', deployment):
        raise ValueError('Invalid deployment identity')
    db = sqlite3.connect(f'{(state / "journal.sqlite3").resolve().as_uri()}?mode=ro', uri=True)
    db.row_factory = sqlite3.Row
    try:
        rows = db.execute('''SELECT s.*,r.* FROM sources s JOIN runs r USING(sha256)
                             WHERE s.collection=? AND r.deployment=? ORDER BY s.source_id''',
                          (collection, deployment)).fetchall()
        reports = []
        for row in rows:
            metadata = json.loads(row['metadata'])
            item = {'source': metadata, 'status': row['status'], 'error': row['error'],
                    'original': json.loads(row['ingest'])['typed_object_ref'] if row['ingest'] else None,
                    'text_sha256': row['text_sha256']}
            if row['text_sha256']:
                raw = (state / 'text' / deployment / (row['sha256'] + '.json')).read_bytes()
                if sha256(raw) != row['text_sha256']:
                    raise ValueError('Local extracted text changed')
                text = json.loads(raw)
                pages = [p for p in page_texts(text) if not query or query.casefold() in p['text'].casefold()]
                item.update(output=json.loads(row['catalog']), extraction=text.get('extraction'),
                            pages=pages[:page_limit], matching_pages=len(pages), omitted_pages=max(0, len(pages)-page_limit))
            reports.append(item)
        packet = {'schema_version': 1, 'collection_id': collection, 'deployment_id': deployment,
                  'query': query, 'page_limit_per_source': page_limit, 'reports': reports,
                  'scope': 'Explicit local evidence export; report claims and extracted text are not reviewed facts.'}
        if len(encoded(packet)) > 256 * 1024:
            raise ValueError('Evidence packet exceeds 256 KiB; reduce page limit or narrow query')
        return packet
    finally:
        db.close()


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    load = commands.add_parser('ingest')
    load.add_argument('manifest', type=Path)
    load.add_argument('--state', type=Path, required=True)
    load.add_argument('--world', required=True, help='Already deployed PDF world; this tool never deploys one')
    load.add_argument('--namespace', default='valle-dev')
    load.add_argument('--timeout', type=int, default=180)
    export = commands.add_parser('export')
    export.add_argument('--state', type=Path, required=True)
    export.add_argument('--collection', required=True)
    export.add_argument('--deployment', required=True)
    export.add_argument('--query', default='')
    export.add_argument('--pages', type=int, default=4)
    args = parser.parse_args()
    if args.command == 'ingest':
        if not 1 <= args.timeout <= 3600:
            parser.error('timeout must be 1–3600 seconds')
        result = ingest(args.manifest.resolve(), args.state, Backend(args.namespace, args.world, args.timeout))
        print(json.dumps(result, indent=2))
        return 1 if result['failures'] or any(result['counts']['runs'].get(s) for s in ('needs_ocr', 'rejected', 'failed')) else 0
    if not 1 <= args.pages <= 20:
        parser.error('pages must be 1–20')
    print(json.dumps(evidence_packet(args.state, args.collection, args.deployment, args.query, args.pages), indent=2))
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except Exception as error:
        print(f'bulk-reports: {error}', file=sys.stderr)
        sys.exit(1)
