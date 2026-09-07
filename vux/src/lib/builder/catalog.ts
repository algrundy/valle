// The palette the builder falls back to when vapi is unreachable.
//
// The live catalog is server-owned — the client must never be the authority
// on what can be deployed — but a builder that shows an empty palette when
// the API is down is a builder nobody can learn. These entries are the same
// shape the server returns, so switching between them changes what is
// offered and nothing else.

import type { CatalogEntry } from './model';

export const FALLBACK_CATALOG: CatalogEntry[] = [
	{
		ref: 'catalog/sec-edgar-target',
		label: 'SEC filings',
		summary: 'Watches EDGAR for new filings by the companies you track.',
		kind: 'target',
		consumes: [],
		produces: [
			{ name: 'documents', label: 'Documents', carries: 'filing documents', required: false }
		],
		settings: [
			{
				name: 'forms',
				label: 'Forms',
				kind: 'text_list',
				required: true,
				help: 'Which filing forms to collect, e.g. 10-K.',
				choices: []
			},
			{
				name: 'companies',
				label: 'Companies',
				kind: 'text_list',
				required: false,
				help: 'Leave empty to follow every company in the space.',
				choices: []
			}
		],
		available: true,
		unavailableReason: ''
	},
	{
		ref: 'catalog/filing-extractor',
		label: 'Extract 10-K',
		summary: 'Pulls structured financial records out of a filing.',
		kind: 'extractor',
		consumes: [
			{ name: 'documents', label: 'Documents', carries: 'filing documents', required: true }
		],
		produces: [
			{ name: 'records', label: 'Records', carries: 'financial records', required: false },
			{ name: 'text', label: 'Searchable text', carries: 'document text', required: false }
		],
		settings: [
			{
				name: 'sections',
				label: 'Sections',
				kind: 'text_list',
				required: false,
				help: 'Restrict extraction to named sections.',
				choices: []
			}
		],
		available: true,
		unavailableReason: ''
	},
	{
		ref: 'catalog/fact-compiler',
		label: 'Annual revenue',
		summary: 'Turns extracted records into a cited, durable claim.',
		kind: 'fact',
		consumes: [
			{ name: 'records', label: 'Records', carries: 'financial records', required: true }
		],
		produces: [{ name: 'facts', label: 'Facts', carries: 'facts', required: false }],
		settings: [
			{
				name: 'concept',
				label: 'Concept',
				kind: 'text',
				required: true,
				help: 'The reported concept this fact is built from.',
				choices: []
			},
			{
				name: 'identity',
				label: 'Identity',
				kind: 'text_list',
				required: true,
				help: 'Fields that make one fact distinct from another.',
				choices: []
			}
		],
		available: true,
		unavailableReason: ''
	},
	{
		ref: 'catalog/text-indexer',
		label: 'Filing index',
		summary: 'Makes document text searchable.',
		kind: 'indexer',
		consumes: [{ name: 'text', label: 'Text', carries: 'document text', required: true }],
		produces: [{ name: 'index', label: 'Index', carries: 'a search index', required: false }],
		settings: [
			{
				name: 'analyzer',
				label: 'Analyzer',
				kind: 'choice',
				required: false,
				help: 'How text is tokenised before indexing.',
				choices: ['standard', 'english', 'raw']
			}
		],
		available: true,
		unavailableReason: ''
	},
	{
		ref: 'catalog/fact-store',
		label: 'Fact store',
		summary: 'Keeps compiled facts queryable. Stays running.',
		kind: 'service',
		consumes: [{ name: 'facts', label: 'Facts', carries: 'facts', required: true }],
		produces: [],
		settings: [
			{
				name: 'retention_days',
				label: 'Retention (days)',
				kind: 'number',
				required: false,
				help: 'How long superseded facts stay readable.',
				choices: []
			}
		],
		available: true,
		unavailableReason: ''
	},
	{
		ref: 'catalog/tantivy',
		label: 'Tantivy',
		summary: 'Serves search over an index. Stays running.',
		kind: 'service',
		consumes: [{ name: 'index', label: 'Index', carries: 'a search index', required: true }],
		produces: [],
		settings: [],
		available: true,
		unavailableReason: ''
	}
];
