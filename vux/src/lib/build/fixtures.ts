// Local fallback data for the Build pages, used only when vapi is
// unreachable. It's not invented — it's what BuildApi::assemble in
// crates/vapi actually derives from crates/valang/examples/newageb.val
// (and the small hand-written market-risk fixture beside it), reproduced
// here so the builder still shows something honest offline.

import type { SystemGraph, WorldSummary } from './contracts';

export const worldSummaryFixtures: WorldSummary[] = [
	{ id: 'sec-research', label: '10-K intelligence', valid: true, systemCount: 4, blueprintCount: 8 },
	{ id: 'market-risk', label: 'Market risk scoring', valid: true, systemCount: 2, blueprintCount: 3 }
];

export const systemGraphFixtures: Record<string, SystemGraph> = {
	'sec-research': {
		worldId: 'sec-research',
		worldLabel: '10-K intelligence',
		valid: true,
		blueprintCount: 8,
		parallelPathCount: 3,
		diagnostics: [],
		nodes: [
			{ id: 'fetch-10k-filings', label: 'fetch-10k-filings', kind: 'system', role: 'target', detail: 'virgil:sec-edgar-target@1.0.0' },
			{ id: 'extract-10k', label: 'extract-10k', kind: 'system', role: 'extractor', detail: 'virgil:sec-filing-extractor@1.0.0' },
			{ id: 'compile-annual-revenue', label: 'compile-annual-revenue', kind: 'system', role: 'fact-compiler', detail: 'virgil:fact-compiler@1.0.0' },
			{ id: 'index-10k', label: 'index-10k', kind: 'system', role: 'indexer', detail: 'virgil:tantivy-indexer@1.0.0' },
			{ id: 'tracked-company', label: 'tracked-company', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'refresh-10k', label: 'refresh-10k', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'sec-filing', label: 'sec-filing', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'fetch-status', label: 'fetch-status', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'financial-candidate', label: 'financial-candidate', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'filing-search-document', label: 'filing-search-document', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'annual-revenue@1.0.0', label: 'annual-revenue', kind: 'blueprint', role: 'fact', detail: '1.0.0' },
			{ id: 'filings-search-index', label: 'filings-search-index', kind: 'blueprint', role: 'data', detail: '' }
		],
		edges: [
			{ sourceId: 'tracked-company', targetId: 'fetch-10k-filings' },
			{ sourceId: 'refresh-10k', targetId: 'fetch-10k-filings' },
			{ sourceId: 'fetch-10k-filings', targetId: 'sec-filing' },
			{ sourceId: 'fetch-10k-filings', targetId: 'fetch-status' },
			{ sourceId: 'sec-filing', targetId: 'extract-10k' },
			{ sourceId: 'extract-10k', targetId: 'financial-candidate' },
			{ sourceId: 'extract-10k', targetId: 'filing-search-document' },
			{ sourceId: 'financial-candidate', targetId: 'compile-annual-revenue' },
			{ sourceId: 'compile-annual-revenue', targetId: 'annual-revenue@1.0.0' },
			{ sourceId: 'filing-search-document', targetId: 'index-10k' },
			{ sourceId: 'index-10k', targetId: 'filings-search-index' }
		]
	},
	'market-risk': {
		worldId: 'market-risk',
		worldLabel: 'Market risk scoring',
		valid: true,
		blueprintCount: 3,
		parallelPathCount: 1,
		diagnostics: [],
		nodes: [
			{ id: 'fetch-market-filings', label: 'fetch-market-filings', kind: 'system', role: 'target', detail: 'virgil:sec-edgar-target@1.0.0' },
			{ id: 'score-market-risk', label: 'score-market-risk', kind: 'system', role: 'fact-compiler', detail: 'virgil:fact-compiler@1.0.0' },
			{ id: 'tracked-company', label: 'tracked-company', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'market-filing', label: 'market-filing', kind: 'blueprint', role: 'data', detail: '' },
			{ id: 'risk-score@1.0.0', label: 'risk-score', kind: 'blueprint', role: 'fact', detail: '1.0.0' }
		],
		edges: [
			{ sourceId: 'tracked-company', targetId: 'fetch-market-filings' },
			{ sourceId: 'fetch-market-filings', targetId: 'market-filing' },
			{ sourceId: 'market-filing', targetId: 'score-market-risk' },
			{ sourceId: 'score-market-risk', targetId: 'risk-score@1.0.0' }
		]
	}
};
