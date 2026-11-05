"""Offline recovery and provenance tests; live acceptance is a separate run."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('bulk', Path(__file__).with_name('bulk-reports.py'))
bulk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bulk)

DEPLOYMENT = '01a122c0-6f8b-79f2-9d15-d72f917c6c50'


class Backend:
    world = 'test-reports'
    timeout = 1

    def __init__(self):
        self.uploads = []
        self.jobs = {}
        self.fail_after_commit = False
        self.blank = False
        self.terminal = None

    def plan(self):
        return {'deployment_id': DEPLOYMENT, 'world_id': self.world}

    def upload(self, data, contract, media_type, extension, prefix):
        self.uploads.append(contract)
        if contract == 'document.pdf':
            self.source = bulk.sha256(data)
        return {'typed_object_ref': {'contract': contract, 'object': {'digest': bulk.sha256(data)}}}

    def schedule(self, work):
        result = self.jobs.setdefault(work['idempotency_key'], {'job_id': 'same-job',
            'execution_id': work['execution_id'], 'trace_id': work['trace_id']})
        if self.fail_after_commit:
            self.fail_after_commit = False
            raise TimeoutError('lost response after admission')
        return result

    def output(self, execution, deployment):
        if self.terminal:
            return []
        return [{'source_job_id': 'same-job', 'object': {'key': 'immutable-text'}, 'execution_id': execution}]

    def failure(self, job, deployment):
        return self.terminal

    def verified(self, reference):
        text = '' if self.blank else 'Report evidence'
        return bulk.encoded({'source': {'sha256': self.source}, 'extraction': {'page_count': 1},
            'canonical_text': text, 'pages': [{'page': 1, 'start': 0, 'end': len(text),
            'evidence_ref': f'pdf:sha256:{self.source}#page=1'}]})


class BulkTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.pdf = self.root / 'report.pdf'
        self.pdf.write_bytes(b'%PDF-1.7\nminimal test source')
        self.metadata = dict(source_id='report-1', title='Report one', url='https://example.test/report',
                             path='report.pdf', sha256=bulk.sha256(self.pdf.read_bytes()))
        self.manifest = self.root / 'manifest.json'
        self.write_manifest([self.metadata])
        self.state = self.root / 'state'
        self.backend = Backend()

    def write_manifest(self, reports):
        self.manifest.write_text(json.dumps(dict(schema_version=1, collection_id='test', reports=reports)))

    def run_batch(self):
        return bulk.ingest(self.manifest, self.state, self.backend)

    def test_replay_and_duplicate_bytes_preserve_distinct_sources_and_one_job(self):
        other = {**self.metadata, 'source_id': 'report-2', 'title': 'Another publication'}
        self.write_manifest([self.metadata, other])
        first = self.run_batch()
        second = self.run_batch()
        self.assertEqual(first['counts'], second['counts'])
        self.assertEqual(first['counts'], {'sources': 2, 'artifacts': 1, 'runs': {'completed': 1}})
        self.assertEqual(len(self.backend.jobs), 1)
        self.assertEqual(self.backend.uploads, ['bulk-source-manifest-v1', 'document.pdf'])
        packet = bulk.evidence_packet(self.state, 'test', DEPLOYMENT, 'evidence', 1)
        self.assertEqual(len(packet['reports']), 2)
        self.assertEqual(packet['reports'][0]['pages'][0]['page'], 1)
        self.assertIn('original', packet['reports'][0])

    def test_lost_schedule_response_resumes_with_same_job_and_kept_original(self):
        self.backend.fail_after_commit = True
        first = self.run_batch()
        self.assertEqual(first['counts']['runs'], {'failed': 1})
        second = self.run_batch()
        self.assertFalse(second['failures'])
        self.assertEqual(len(self.backend.jobs), 1)
        self.assertEqual(self.backend.uploads.count('document.pdf'), 1)
        self.assertEqual((self.state / 'originals' / (self.metadata['sha256'] + '.pdf')).read_bytes(), self.pdf.read_bytes())

    def test_bad_batch_is_rejected_before_any_remote_operations(self):
        self.write_manifest([self.metadata, {**self.metadata, 'source_id': 'other', 'sha256': '0' * 64}])
        with self.assertRaises(ValueError):
            self.run_batch()
        self.assertEqual(self.backend.uploads, [])
        self.assertFalse(self.state.exists())

    def test_tampered_export_is_rejected(self):
        self.run_batch()
        text = self.state / 'text' / DEPLOYMENT / (self.metadata['sha256'] + '.json')
        text.write_text('{}')
        with self.assertRaisesRegex(ValueError, 'text changed'):
            bulk.evidence_packet(self.state, 'test', DEPLOYMENT)

    def test_empty_text_is_visible_as_needs_ocr(self):
        self.backend.blank = True
        result = self.run_batch()
        self.assertEqual(result['counts']['runs'], {'needs_ocr': 1})
        packet = bulk.evidence_packet(self.state, 'test', DEPLOYMENT)
        self.assertEqual(packet['reports'][0]['status'], 'needs_ocr')
        self.assertEqual(packet['reports'][0]['original']['contract'], 'document.pdf')

    def test_source_metadata_is_not_silently_overwritten(self):
        self.run_batch()
        self.write_manifest([{**self.metadata, 'url': 'https://different.test/report'}])
        with self.assertRaisesRegex(ValueError, 'metadata changed'):
            self.run_batch()

    def test_terminal_ocr_failure_is_preserved_and_not_rescheduled(self):
        self.backend.terminal = 'ocr_required: scanned pages'
        result = self.run_batch()
        self.assertEqual(result['counts']['runs'], {'needs_ocr': 1})
        self.assertEqual(len(self.backend.jobs), 1)
        self.run_batch()
        self.assertEqual(len(self.backend.jobs), 1)
        packet = bulk.evidence_packet(self.state, 'test', DEPLOYMENT)
        self.assertEqual(packet['reports'][0]['error'], 'ocr_required: scanned pages')
        self.assertNotIn('pages', packet['reports'][0])

    def test_invalid_page_offsets_are_rejected(self):
        with self.assertRaises(ValueError):
            bulk.page_texts({'canonical_text': 'abc', 'source': {'sha256': 'digest'},
                'extraction': {'page_count': 1}, 'pages': [{'page': 1, 'start': 0, 'end': 99}]})

    def test_export_cannot_use_deployment_as_a_path(self):
        self.run_batch()
        with self.assertRaises(ValueError):
            bulk.evidence_packet(self.state, 'test', '../escape')


if __name__ == '__main__':
    unittest.main()
