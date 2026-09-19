// Synthetic design fixtures. These records are not observations about real wallets.
export type EntityKind = 'token' | 'wallet' | 'document' | 'pool';
export type Entity = {
	id: string;
	label: string;
	kind: EntityKind;
	detail: string;
	x: number;
	y: number;
	facts: number;
	connections: number;
};
export type Edge = { id: string; from: string; to: string; label: string };
export const seeds: Entity[] = [
	{
		id: 'yzy',
		label: 'YZY launch study',
		kind: 'token',
		detail: 'Investigation subject · synthetic preview',
		x: 470,
		y: 300,
		facts: 24,
		connections: 11
	},
	{
		id: 'wallet-a',
		label: 'Sample wallet A',
		kind: 'wallet',
		detail: 'Unattributed · demo address A',
		x: 230,
		y: 160,
		facts: 8,
		connections: 7
	},
	{
		id: 'wallet-b',
		label: 'Sample wallet B',
		kind: 'wallet',
		detail: 'Unattributed · demo address B',
		x: 740,
		y: 155,
		facts: 6,
		connections: 7
	},
	{
		id: 'pool',
		label: 'Sample liquidity pool',
		kind: 'pool',
		detail: 'Illustrative trading venue',
		x: 740,
		y: 435,
		facts: 12,
		connections: 7
	},
	{
		id: 'transfers',
		label: 'Launch transfers.csv',
		kind: 'document',
		detail: '24 synthetic rows · illustrative source',
		x: 250,
		y: 460,
		facts: 24,
		connections: 7
	},
	{
		id: 'notes',
		label: 'Research notes',
		kind: 'document',
		detail: 'Working questions · no verified findings',
		x: 485,
		y: 570,
		facts: 3,
		connections: 7
	}
];
export const seedEdges: Edge[] = [
	{ id: 'a-y', from: 'wallet-a', to: 'yzy', label: 'holds · 8 observations' },
	{ id: 'b-y', from: 'wallet-b', to: 'yzy', label: 'holds · 6 observations' },
	{ id: 'y-p', from: 'yzy', to: 'pool', label: 'traded in · 12 records' },
	{ id: 't-y', from: 'transfers', to: 'yzy', label: 'documented in' },
	{ id: 'n-y', from: 'notes', to: 'yzy', label: 'research context' }
];
export type Transfer = {
	id: string;
	timestamp: string;
	from: string;
	to: string;
	amount: string;
	signature: string;
};
export const transfers: Transfer[] = Array.from({ length: 24 }, (_, i) => ({
	id: `sample-${i + 1}`,
	timestamp: `2025-08-21T02:${String(i * 2).padStart(2, '0')}:00Z`,
	from: i % 3 === 0 ? 'Sample liquidity pool' : 'Sample wallet A',
	to: i % 3 === 0 ? 'Sample wallet A' : 'Sample wallet B',
	amount: String(1200 + i * 375),
	signature: `DEMO-TX-${String(i + 1).padStart(4, '0')}`
}));
export const sampleCsv = [
	'timestamp,from,to,amount,signature',
	...transfers.map((r) => [r.timestamp, r.from, r.to, r.amount, r.signature].join(','))
].join('\n');
export const glyphs: Record<EntityKind, string> = {
	token: '◈',
	wallet: '◇',
	document: '▤',
	pool: '◎'
};

// An asynchronous page boundary to replace with an API. Children are generated
// only when requested, rather than constructing a large hidden graph at startup.
export async function neighbors(
	parent: Entity,
	offset: number,
	pageSize = 3
): Promise<{ nodes: Entity[]; edges: Edge[]; next: number | null }> {
	await new Promise((resolve) => setTimeout(resolve, 280));
	const end = Math.min(6, offset + pageSize);
	const nodes = Array.from({ length: Math.max(0, end - offset) }, (_, i) => {
		const index = offset + i;
		const angle = (index / 6) * Math.PI * 2;
		return {
			id: `${parent.id}/related-${index}`,
			label: `Related ${index % 2 ? 'record' : 'wallet'} ${index + 1}`,
			kind: (index % 2 ? 'document' : 'wallet') as EntityKind,
			detail: `Synthetic relationship to ${parent.label}`,
			x: parent.x + Math.cos(angle) * 265,
			y: parent.y + Math.sin(angle) * 230,
			facts: index + 2,
			connections: 7
		};
	});
	return {
		nodes,
		edges: nodes.map((n) => ({
			id: `${parent.id}:${n.id}`,
			from: parent.id,
			to: n.id,
			label: n.kind === 'document' ? 'supported by' : 'transferred to'
		})),
		next: end < 6 ? end : null
	};
}

// A deliberately small, explicit Tantivy-style preview grammar. Production
// Tantivy evaluation belongs on the server; unsupported expressions fail visibly.
export function searchEntities(
	query: string,
	mode: 'search' | 'tantivy',
	entities: Entity[]
): Entity[] {
	const input = query.trim();
	if (!input) return entities;
	if (mode === 'search')
		return entities.filter((n) =>
			`${n.label} ${n.kind} ${n.detail}`.toLowerCase().includes(input.toLowerCase())
		);
	const tokens = input.match(/(?:[a-z_]+:)?"[^"]*"|[^\s]+/g) ?? [];
	if ((input.match(/"/g)?.length ?? 0) % 2 || /[()[\]{}~^*?\\]/.test(input))
		throw new Error(
			'Preview supports words, quoted phrases, kind: and label:, joined with AND / OR / NOT.'
		);
	type Predicate = (n: Entity) => boolean;
	const clauses: Predicate[][] = [[]];
	let negate = false;
	let needsTerm = true;
	for (const token of tokens) {
		if (token === 'NOT') {
			if (negate) throw new Error('Add a term after NOT.');
			negate = true;
			continue;
		}
		if (token === 'AND' || token === 'OR') {
			if (needsTerm || negate) throw new Error(`Add a term before ${token}.`);
			if (token === 'OR') clauses.push([]);
			needsTerm = true;
			continue;
		}
		const match = token.match(/^(?:(kind|label):)?("[^"]*"|[^:]+)$/);
		if (!match) throw new Error('Unknown field. Use kind: or label: in this preview.');
		const [, field, raw] = match;
		const value = raw.replace(/^"|"$/g, '').toLowerCase();
		if (!value) throw new Error('Enter a value after the field name.');
		const inverse = negate;
		clauses[clauses.length - 1].push((n) => {
			const text =
				field === 'kind'
					? n.kind
					: field === 'label'
						? n.label
						: `${n.label} ${n.detail} ${n.kind}`;
			const hit = field === 'kind' ? text === value : text.toLowerCase().includes(value);
			return inverse ? !hit : hit;
		});
		negate = false;
		needsTerm = false;
	}
	if (needsTerm || negate) throw new Error('Complete the expression with a search term.');
	return entities.filter((n) =>
		clauses.some((clause) => clause.every((predicate) => predicate(n)))
	);
}

export function parseCsv(text: string, delimiter = ','): string[][] {
	const rows: string[][] = [];
	let row: string[] = [];
	let cell = '';
	let quoted = false;
	const input = text.replace(/^\uFEFF/, '');
	for (let i = 0; i < input.length; i++) {
		const char = input[i];
		if (char === '"') {
			if (quoted && input[i + 1] === '"') {
				cell += '"';
				i++;
			} else quoted = !quoted;
		} else if (char === delimiter && !quoted) {
			row.push(cell);
			cell = '';
		} else if ((char === '\n' || char === '\r') && !quoted) {
			if (char === '\r' && input[i + 1] === '\n') i++;
			row.push(cell);
			if (row.some((c) => c !== '')) rows.push(row);
			row = [];
			cell = '';
		} else cell += char;
	}
	if (quoted) throw new Error('A quoted field is unfinished. Check the CSV and try again.');
	row.push(cell);
	if (row.some((c) => c !== '')) rows.push(row);
	return rows;
}
export type Profile = {
	name: string;
	headers: string[];
	rows: string[][];
	types: string[];
	included: boolean[];
	identity: string;
	synthetic: boolean;
};
export function inferProfile(
	name: string,
	text: string,
	delimiter = ',',
	header = true,
	synthetic = false
): Profile {
	let headers: string[];
	let rows: string[][];
	if (name.toLowerCase().endsWith('.json')) {
		const value: unknown = JSON.parse(text);
		if (
			!Array.isArray(value) ||
			!value.length ||
			!value.every((v) => v && typeof v === 'object' && !Array.isArray(v))
		)
			throw new Error('Use a JSON array of objects for this preview.');
		headers = [...new Set(value.flatMap((v) => Object.keys(v)))];
		rows = value.map((v) =>
			headers.map((h) => {
				const item = v[h];
				return item == null ? '' : typeof item === 'object' ? JSON.stringify(item) : String(item);
			})
		);
	} else {
		const parsed = parseCsv(text, delimiter);
		if (!parsed.length) throw new Error('This file has no records.');
		headers = header
			? parsed[0].map((h, i) => h.trim() || `column_${i + 1}`)
			: parsed[0].map((_, i) => `column_${i + 1}`);
		rows = header ? parsed.slice(1) : parsed;
		if (rows.some((r) => r.length !== headers.length))
			throw new Error('Rows have different field counts. Check the delimiter or repair the file.');
	}
	if (!rows.length) throw new Error('The file has headers but no data rows.');
	if (headers.length > 60) throw new Error('This preview supports up to 60 fields.');
	if (new Set(headers).size !== headers.length) throw new Error('Column names must be unique.');
	const types = headers.map((h, i) => {
		const values = rows
			.slice(0, 100)
			.map((r) => r[i])
			.filter(Boolean);
		if (!values.length) return 'Text';
		if (/id|signature|address/i.test(h)) return 'Identifier';
		if (values.every((v) => /^\d{4}-\d{2}-\d{2}(T.*)?$/.test(v))) return 'Timestamp';
		if (values.every((v) => /^(true|false)$/i.test(v))) return 'Boolean';
		if (values.every((v) => /^-?\d+(\.\d+)?$/.test(v))) return 'Number';
		return 'Text';
	});
	return {
		name,
		headers,
		rows,
		types,
		included: headers.map(() => true),
		identity: headers.find((_, i) => types[i] === 'Identifier') ?? headers[0],
		synthetic
	};
}
export const PROFILE_KEY = 'vux.investigation.profile.v1';
export const MAP_KEY = 'vux.investigation.mapping.v1';
export function readProfile(): Profile | null {
	try {
		const raw = localStorage.getItem(PROFILE_KEY);
		if (!raw) return null;
		const p = JSON.parse(raw);
		return p &&
			typeof p.name === 'string' &&
			Array.isArray(p.headers) &&
			p.headers.every((h: unknown) => typeof h === 'string') &&
			Array.isArray(p.rows) &&
			p.rows.every((r: unknown) => Array.isArray(r) && r.every((c) => typeof c === 'string')) &&
			Array.isArray(p.types) &&
			Array.isArray(p.included) &&
			p.headers.length === p.types.length &&
			p.headers.length === p.included.length
			? p
			: null;
	} catch {
		return null;
	}
}
