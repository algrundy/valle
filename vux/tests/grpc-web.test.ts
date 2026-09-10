import test from 'node:test';
import assert from 'node:assert/strict';
import { createClient, ConnectError, Code } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { ComposerService, SymbolKind, CommitIntent } from '../src/lib/api/gen/valle/v1/composer_pb.ts';

// Opt in against a throwaway Vapi process, not a production server.
test('real gRPC-Web transports the map and its settings through Vapi', {
	skip: !process.env.VAPI_SMOKE_URL
}, async () => {
	const client = createClient(ComposerService, createGrpcWebTransport({ baseUrl: process.env.VAPI_SMOKE_URL! }));
	const composition = {
		compositionVersion: 1, spaceId: 'composer-smoke', compositionId: `smoke-${crypto.randomUUID()}`,
		title: 'Wire smoke test', symbols: [
			{ id: 'source', kind: SymbolKind.TARGET, label: 'SEC filings', catalogRef: 'catalog/sec-edgar-target', settings: { forms: ['10-K'] } },
			{ id: 'extract', kind: SymbolKind.EXTRACTOR, label: 'Extract', catalogRef: 'catalog/filing-extractor' }
		], links: [{ id: 'link', fromSymbolId: 'source', toSymbolId: 'extract', fromPort: 'documents', toPort: 'documents' }]
	};
	const plan = await client.planComposition({ composition });
	assert.equal(plan.deployable, true, JSON.stringify(plan.diagnostics));
	assert.equal(plan.units.length, 2);
	await client.saveComposition({ composition, baseRevision: 0n });
	const saved = await client.loadComposition({ spaceId: composition.spaceId, compositionId: composition.compositionId });
	assert.deepEqual(saved.composition?.symbols[0].settings, { forms: ['10-K'] });
	const invalid = structuredClone(composition);
	invalid.symbols[0].settings = { forms: [] };
	const rejected = await client.planComposition({ composition: invalid });
	assert.equal(rejected.deployable, false);
	assert.ok(rejected.diagnostics.some((diagnostic) => diagnostic.code === 'missing_setting' || diagnostic.code === 'invalid_setting'));
	const stale = await client.commitComposition({ composition, intent: CommitIntent.DEPLOY,
		requestKey: 'stale-preview', expectedCompositionDigest: 'wrong-digest' });
	assert.equal(stale.accepted, false);
	if (process.env.VAPI_SMOKE_NO_DATABASE === '1') {
		await assert.rejects(client.commitComposition({ composition, intent: CommitIntent.DEPLOY,
			requestKey: 'no-database', expectedCompositionDigest: plan.compositionDigest }),
			(error: unknown) => error instanceof ConnectError && error.code === Code.FailedPrecondition);
	}
});
