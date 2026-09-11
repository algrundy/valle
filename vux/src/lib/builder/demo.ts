// A fixed palette used ONLY when the app is explicitly built in demo mode
// (`PUBLIC_VUX_DEMO_MODE=1`) — see `isDemoMode`/`loadCatalog` in
// `$lib/api/composer.ts`. This must never be reachable from a production
// build: the live catalog is server-owned, and a builder that quietly shows
// a stale local palette when VAPI/VGate is down is a builder that lets
// someone draw and "validate" a system that was never real. Demo mode exists
// so the builder can still be *looked at* without a running backend; it is
// visibly marked in the UI and Deploy stays disabled the whole time.

import type { CatalogEntry } from './model';

export const DEMO_CATALOG: CatalogEntry[] = [
	{
		ref: 'catalog/sec-edgar-target',
		label: 'SEC filings',
		summary: 'Watches EDGAR for new filings by the companies you track.',
		kind: 'target',
		consumes: [],
		produces: [
			{
				name: 'documents',
				label: 'Documents',
				carries: 'filing.documents',
				required: false,
				multiple: false,
				description: ''
			}
		],
		settings: [
			{
				name: 'forms',
				label: 'Forms',
				kind: 'text_list',
				required: true,
				help: 'Which filing forms to collect, e.g. 10-K.',
				choices: [],
				defaultValue: null,
				sensitive: false,
				applyMode: 'invocation'
			},
			{
				name: 'companies',
				label: 'Companies',
				kind: 'text_list',
				required: false,
				help: 'Leave empty to follow every company in the space.',
				choices: [],
				defaultValue: null,
				sensitive: false,
				applyMode: 'invocation'
			}
		],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	},
	{
		ref: 'catalog/filing-extractor',
		label: 'Extract 10-K',
		summary: 'Pulls structured financial records out of a filing.',
		kind: 'extractor',
		consumes: [
			{
				name: 'documents',
				label: 'Documents',
				carries: 'filing.documents',
				required: true,
				multiple: false,
				description: ''
			}
		],
		produces: [
			{
				name: 'records',
				label: 'Records',
				carries: 'financial.records',
				required: false,
				multiple: false,
				description: ''
			},
			{
				name: 'text',
				label: 'Searchable text',
				carries: 'document.text',
				required: false,
				multiple: false,
				description: ''
			}
		],
		settings: [
			{
				name: 'sections',
				label: 'Sections',
				kind: 'text_list',
				required: false,
				help: 'Restrict extraction to named sections.',
				choices: [],
				defaultValue: null,
				sensitive: false,
				applyMode: 'invocation'
			}
		],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	},
	{
		ref: 'catalog/fact-compiler',
		label: 'Annual revenue',
		summary: 'Turns extracted records into a cited, durable claim.',
		kind: 'fact',
		consumes: [
			{
				name: 'records',
				label: 'Records',
				carries: 'financial.records',
				required: true,
				multiple: false,
				description: ''
			}
		],
		produces: [
			{
				name: 'facts',
				label: 'Facts',
				carries: 'facts',
				required: false,
				multiple: false,
				description: ''
			}
		],
		settings: [
			{
				name: 'concept',
				label: 'Concept',
				kind: 'text',
				required: true,
				help: 'The reported concept this fact is built from.',
				choices: [],
				defaultValue: null,
				sensitive: false,
				applyMode: 'invocation'
			},
			{
				name: 'identity',
				label: 'Identity',
				kind: 'text_list',
				required: true,
				help: 'Fields that make one fact distinct from another.',
				choices: [],
				defaultValue: null,
				sensitive: false,
				applyMode: 'invocation'
			}
		],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	},
	{
		ref: 'catalog/text-indexer',
		label: 'Filing index',
		summary: 'Makes document text searchable.',
		kind: 'indexer',
		consumes: [
			{
				name: 'text',
				label: 'Text',
				carries: 'document.text',
				required: true,
				multiple: false,
				description: ''
			}
		],
		produces: [
			{
				name: 'index',
				label: 'Index',
				carries: 'search.index',
				required: false,
				multiple: false,
				description: ''
			}
		],
		settings: [
			{
				name: 'analyzer',
				label: 'Analyzer',
				kind: 'choice',
				required: false,
				help: 'How text is tokenised before indexing.',
				choices: ['standard', 'english', 'raw'],
				defaultValue: 'standard',
				sensitive: false,
				applyMode: 'invocation'
			}
		],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	},
	{
		ref: 'catalog/fact-store',
		label: 'Fact store',
		summary: 'Keeps compiled facts queryable. Stays running.',
		kind: 'service',
		consumes: [
			{
				name: 'facts',
				label: 'Facts',
				carries: 'facts',
				required: true,
				multiple: true,
				description: ''
			}
		],
		produces: [],
		settings: [
			{
				name: 'retention_days',
				label: 'Retention (days)',
				kind: 'number',
				required: false,
				help: 'How long superseded facts stay readable.',
				choices: [],
				defaultValue: 90,
				sensitive: false,
				applyMode: 'invocation'
			}
		],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	},
	{
		ref: 'catalog/tantivy',
		label: 'Tantivy',
		summary: 'Serves search over an index. Stays running.',
		kind: 'service',
		consumes: [
			{
				name: 'index',
				label: 'Index',
				carries: 'search.index',
				required: true,
				multiple: false,
				description: ''
			}
		],
		produces: [],
		settings: [],
		available: true,
		unavailableReason: '',
		version: '0.0.0-demo',
		tags: ['demo']
	}
];
