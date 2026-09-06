import type {
	DocumentViewEnvelope,
	TableViewEnvelope,
	TramGraphViewEnvelope,
	XYViewEnvelope
} from './contracts';

export const tramGraphFixture: TramGraphViewEnvelope = {
	id: 'view:tram-graph:whole-foods',
	kind: 'tram_graph',
	title: 'Whole Foods Market',
	subtitle: 'Material relationships · last 3 years',
	generatedAt: '2026-08-06T14:20:00Z',
	queryRevision: 'query:trams:9',
	data: {
		nodes: [
			{
				id: 'whole-foods',
				label: 'Whole Foods',
				subtitle: 'Retailer · Amazon subsidiary',
				x: 48,
				y: 43,
				components: [
					{ componentId: 'sec-filing', label: 'SEC filing' },
					{ componentId: 'annual-revenue', label: 'Annual revenue' }
				]
			},
			{
				id: 'us-dairy',
				label: 'US Dairy',
				subtitle: 'Food producer',
				x: 73,
				y: 23,
				components: [{ componentId: 'tracked-company', label: 'Tracked company' }]
			},
			{
				id: 'organic-milk',
				label: 'Organic Milk',
				subtitle: 'Product organization',
				x: 20,
				y: 20,
				components: [{ componentId: 'tracked-company', label: 'Tracked company' }]
			},
			{
				id: 'mara-vale',
				label: 'Mara Vale',
				subtitle: 'Officer · Director',
				x: 76,
				y: 70,
				components: [{ componentId: 'financial-candidate', label: 'Financial candidate' }]
			},
			{
				id: 'def14a',
				label: '2026 Proxy',
				subtitle: 'DEF 14A · 4 days ago',
				x: 24,
				y: 72,
				components: [{ componentId: 'filing-search-document', label: 'Search document' }]
			}
		],
		edges: [
			{ id: 'e1', from: 'organic-milk', to: 'us-dairy', relation: 'supplied by', evidenceCount: 6 },
			{ id: 'e2', from: 'us-dairy', to: 'whole-foods', relation: 'supplies', evidenceCount: 11 },
			{ id: 'e3', from: 'whole-foods', to: 'mara-vale', relation: 'officer', evidenceCount: 8 },
			{ id: 'e4', from: 'whole-foods', to: 'def14a', relation: 'disclosed in', evidenceCount: 18 }
		]
	}
};

export const documentFixture: DocumentViewEnvelope = {
	id: 'view:document:whole-foods-proxy',
	kind: 'document',
	title: '2026 Proxy Statement',
	subtitle: 'Whole Foods Market · DEF 14A',
	generatedAt: '2026-08-06T14:20:00Z',
	queryRevision: 'query:documents:4',
	data: {
		documentId: 'document:def14a:2026',
		documentType: 'DEF 14A',
		filedAt: '2026-07-29',
		source: 'SEC EDGAR',
		pageCount: 86,
		anchors: [
			{ id: 'evidence:compensation', documentId: 'document:def14a:2026', page: 42, label: 'Executive compensation table' },
			{ id: 'evidence:related-party', documentId: 'document:def14a:2026', page: 61, label: 'Related-party transaction disclosure' }
		],
		blocks: [
			{ id: 'h1', kind: 'heading', text: 'Executive Compensation' },
			{
				id: 'p1', kind: 'paragraph',
				text: 'The compensation committee reviewed total compensation against operating performance, revenue growth, and strategic execution. The committee approved a special retention award following the close of the fiscal year.',
				highlights: [
					{ phrase: 'special retention award', tone: 'risk', evidenceId: 'evidence:compensation' },
					{ phrase: 'operating performance', tone: 'fact', evidenceId: 'evidence:compensation' }
				]
			},
			{
				id: 't1', kind: 'table',
				rows: [
					['Named executive officer', 'Salary', 'Stock awards', 'Total'],
					['Mara Vale', '$925,000', '$4,800,000', '$6,214,000'],
					['Jon Bell', '$640,000', '$1,900,000', '$2,884,000']
				]
			},
			{ id: 'h2', kind: 'heading', text: 'Transactions with Related Persons' },
			{
				id: 'p2', kind: 'paragraph',
				text: 'During the period, the company purchased distribution services from an entity affiliated with a director. The arrangement was reviewed under the related-person transaction policy.',
				highlights: [
					{ phrase: 'entity affiliated with a director', tone: 'claim', evidenceId: 'evidence:related-party' }
				]
			}
		]
	}
};

export const xyFixture: XYViewEnvelope = {
	id: 'view:xy:cash-conversion',
	kind: 'xy',
	title: 'Revenue vs. operating cash flow',
	subtitle: 'Whole Foods Market · quarterly · USD millions',
	generatedAt: '2026-08-06T14:20:00Z',
	queryRevision: 'query:cash-conversion:2',
	data: {
		xLabel: 'Fiscal quarter',
		yLabel: 'USD millions',
		series: [
			{ id: 'revenue', label: 'Revenue', unit: 'USDm', points: [
				{ x: 'Q1 25', y: 412 }, { x: 'Q2 25', y: 438 }, { x: 'Q3 25', y: 461 }, { x: 'Q4 25', y: 488 },
				{ x: 'Q1 26', y: 523 }, { x: 'Q2 26', y: 551 }, { x: 'Q3 26', y: 589 }, { x: 'Q4 26', y: 624 }
			] },
			{ id: 'cash', label: 'Operating cash flow', unit: 'USDm', points: [
				{ x: 'Q1 25', y: 76 }, { x: 'Q2 25', y: 81 }, { x: 'Q3 25', y: 79 }, { x: 'Q4 25', y: 85 },
				{ x: 'Q1 26', y: 72 }, { x: 'Q2 26', y: 69 }, { x: 'Q3 26', y: 64 }, { x: 'Q4 26', y: 58 }
			] }
		]
	}
};

export const tableFixture: TableViewEnvelope = {
	id: 'view:table:material-facts',
	kind: 'table',
	title: 'Material facts',
	subtitle: 'Whole Foods Market · last 12 months',
	generatedAt: '2026-08-06T14:20:00Z',
	queryRevision: 'query:material-facts:7',
	data: {
		columns: [
			{ key: 'fact', label: 'Fact', kind: 'text' },
			{ key: 'value', label: 'Value', kind: 'text' },
			{ key: 'period', label: 'Period', kind: 'date' },
			{ key: 'source', label: 'Source', kind: 'text' },
			{ key: 'confidence', label: 'Confidence', kind: 'confidence' }
		],
		rows: [
			{ id: 'fact:1', values: { fact: 'Revenue', value: '$624m', period: 'Q4 2026', source: '10-Q', confidence: 0.99 }, evidenceIds: ['evidence:1'] },
			{ id: 'fact:2', values: { fact: 'Operating cash flow', value: '$58m', period: 'Q4 2026', source: '10-Q', confidence: 0.99 }, evidenceIds: ['evidence:2'] },
			{ id: 'fact:3', values: { fact: 'Executive compensation', value: '$6.21m', period: 'FY 2026', source: 'DEF 14A', confidence: 0.97 }, evidenceIds: ['evidence:compensation'] },
			{ id: 'fact:4', values: { fact: 'Related-party purchase', value: '$12.4m', period: 'FY 2026', source: 'DEF 14A', confidence: 0.86 }, evidenceIds: ['evidence:related-party'] },
			{ id: 'fact:5', values: { fact: 'Material supplier', value: 'US Dairy', period: '2026-07-13', source: 'Press release', confidence: 0.82 }, evidenceIds: ['evidence:5'] }
		]
	}
};
