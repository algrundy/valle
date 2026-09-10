import test from 'node:test';
import assert from 'node:assert/strict';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { CompositionSchema } from '../src/lib/api/gen/valle/v1/composer_pb.ts';
import { submissionNotice, type Submission } from '../src/lib/builder/deployment.ts';

function status(state = 'pending'): Submission {
	return { submissionId: 'id', sourceDigest: 'digest', status: state, diagnostic: '', deployments: [] };
}

test('protobuf settings round trip as JSON, including forms', () => {
	const drawing = create(CompositionSchema, {
		compositionVersion: 1, symbols: [{ id: 'source', settings: { forms: ['10-K'], enabled: false, count: 0 } }]
	});
	const restored = fromBinary(CompositionSchema, toBinary(CompositionSchema, drawing));
	assert.deepEqual(restored.symbols[0].settings, { forms: ['10-K'], enabled: false, count: 0 });
});

test('acceptance and compilation alone never mean deployed', () => {
	for (const state of ['pending', 'compiling', 'compiled']) {
		const notice = submissionNotice(status(state));
		assert.equal(notice.tone, 'info');
		assert.equal(notice.terminal, false);
	}
});

test('readiness requires every deployment and every runner to be healthy', () => {
	const submission = status('compiled');
	submission.deployments = [{ deploymentId: 'd', worldId: 'w', revision: 1n, rollbackOf: '', status: 'healthy', runners: [] }];
	assert.equal(submissionNotice(submission).terminal, false);
	submission.deployments[0].runners.push({ runnerId: 'r', lane: 'system', status: 'starting', lastError: '' });
	assert.equal(submissionNotice(submission).terminal, false);
	submission.deployments[0].runners[0].status = 'healthy';
	assert.equal(submissionNotice(submission).tone, 'ok');
	submission.deployments.push({ deploymentId: 'd2', worldId: 'w2', revision: 1n, rollbackOf: '', status: 'starting', runners: [] });
	assert.equal(submissionNotice(submission).tone, 'info');
});

test('compile rejection and runtime failure are visible', () => {
	const rejected = status('rejected');
	rejected.diagnostic = 'invalid runner plan';
	assert.equal(submissionNotice(rejected).text, 'invalid runner plan');
	const failed = status('compiled');
	failed.deployments = [{ deploymentId: 'd', worldId: 'w', revision: 1n, rollbackOf: '', status: 'failed', runners: [
		{ runnerId: 'r', lane: 'service', status: 'failed', lastError: 'image missing' }
	] }];
	assert.equal(submissionNotice(failed).text, 'image missing');
	assert.equal(submissionNotice(failed).tone, 'bad');
});
