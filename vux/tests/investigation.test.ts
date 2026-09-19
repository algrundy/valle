import test from 'node:test';
import assert from 'node:assert/strict';
import {
	inferProfile,
	parseCsv,
	searchEntities,
	seeds,
	neighbors,
	sampleCsv
} from '../src/lib/investigation/model.ts';

test('CSV preview retains quoted commas, embedded newlines, escaped quotes and large IDs', () => {
	const rows = parseCsv(
		'\uFEFFid,note\r\n90071992547409931234,"hello, world"\r\n2,"line one\nline ""two"""'
	);
	assert.deepEqual(rows, [
		['id', 'note'],
		['90071992547409931234', 'hello, world'],
		['2', 'line one\nline "two"']
	]);
});
test('inference handles headerless TSV and refuses malformed or empty sources', () => {
	const p = inferProfile('rows.tsv', 'a\t42\nb\t17', '\t', false);
	assert.deepEqual(p.headers, ['column_1', 'column_2']);
	assert.deepEqual(p.types, ['Text', 'Number']);
	assert.equal(p.rows.length, 2);
	assert.throws(() => inferProfile('x.csv', 'a,b\n1'), /field counts/);
	assert.throws(() => inferProfile('x.csv', 'a,a\n1,2'), /unique/);
	assert.throws(() => inferProfile('x.csv', 'a,b'), /no data/);
	assert.throws(() => parseCsv('a,"broken'), /unfinished/);
});
test('sample and JSON profiles infer fields without coercing source values', () => {
	const p = inferProfile('sample.csv', sampleCsv, ',', true, true);
	assert.equal(p.rows.length, 24);
	assert.equal(p.identity, 'signature');
	assert.equal(p.types[0], 'Timestamp');
	assert.equal(p.types[3], 'Number');
	const json = inferProfile('rows.json', '[{"id":"0012","flag":true},{"id":"0013","extra":"yes"}]');
	assert.deepEqual(json.headers, ['id', 'flag', 'extra']);
	assert.equal(json.rows[0][0], '0012');
	assert.throws(() => inferProfile('rows.json', '{"result":[]}'), /array/);
});
test('search preview respects fields, phrases, boolean precedence and errors', () => {
	assert.equal(searchEntities('sample wallet', 'search', seeds).length, 2);
	assert.deepEqual(
		searchEntities('kind:wallet AND NOT label:"Sample wallet B"', 'tantivy', seeds).map(
			(n) => n.id
		),
		['wallet-a']
	);
	assert.deepEqual(
		searchEntities(
			'kind:document OR kind:wallet AND label:"Sample wallet A"',
			'tantivy',
			seeds
		).map((n) => n.id),
		['wallet-a', 'transfers', 'notes']
	);
	for (const invalid of [
		'kind:',
		'other:wallet',
		'kind:wallet AND',
		'"unclosed',
		'kind:wallet OR OR token',
		'label:Sam*'
	])
		assert.throws(() => searchEntities(invalid, 'tantivy', seeds), invalid);
});
test('relationships are paged, have stable IDs and stop after the last page', async () => {
	const first = await neighbors(seeds[0], 0);
	const second = await neighbors(seeds[0], first.next!);
	assert.equal(first.nodes.length, 3);
	assert.equal(second.nodes.length, 3);
	assert.equal(second.next, null);
	assert.equal(new Set([...first.nodes, ...second.nodes].map((n) => n.id)).size, 6);
	assert.ok(
		first.edges.every((e) => e.from === seeds[0].id && first.nodes.some((n) => n.id === e.to))
	);
	assert.deepEqual((await neighbors(seeds[0], 0)).nodes, first.nodes);
});
