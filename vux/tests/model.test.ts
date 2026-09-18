import test from 'node:test';
import assert from 'node:assert/strict';
import {
	emptyComposition,
	feedbackLinkIds,
	inputAtCapacity,
	linkExists,
	localDiagnostics,
	removeSymbol,
	resolvePort,
	symbolFromCatalog,
	wouldCycle,
	type CatalogEntry,
	type Composition,
	type Port,
	type SettingField
} from '../src/lib/builder/model.ts';

function port(name: string, carries: string, opts: Partial<Port> = {}): Port {
	return { name, label: name, carries, required: false, multiple: false, description: '', ...opts };
}

function setting(name: string, opts: Partial<SettingField> = {}): SettingField {
	return {
		name,
		label: name,
		kind: 'text',
		required: false,
		help: '',
		choices: [],
		defaultValue: null,
		sensitive: false,
		applyMode: 'invocation',
		...opts
	};
}

function entry(ref: string, opts: Partial<CatalogEntry> = {}): CatalogEntry {
	return {
		ref,
		label: ref,
		summary: '',
		kind: 'extractor',
		consumes: [],
		produces: [],
		settings: [],
		available: true,
		unavailableReason: '',
		version: '1.0.0',
		tags: [],
		...opts
	};
}

const extractor = entry('catalog/extractor', {
	kind: 'extractor',
	consumes: [port('documents', 'filing.documents', { required: true })],
	produces: [
		port('records', 'financial.records'),
		port('text', 'document.text')
	]
});

const factCompiler = entry('catalog/fact-compiler', {
	kind: 'fact',
	consumes: [port('records', 'financial.records', { required: true, multiple: false })],
	produces: [port('facts', 'facts')]
});

const factStore = entry('catalog/fact-store', {
	kind: 'service',
	consumes: [port('facts', 'facts', { required: true, multiple: true })],
	produces: []
});

const catalog = [extractor, factCompiler, factStore];

function baseComposition(): Composition {
	return emptyComposition('space', 'comp', 'Test');
}

test('linkExists compares the full four-tuple, not just the symbol pair', () => {
	const composition: Composition = {
		...baseComposition(),
		symbols: [],
		links: [
			{ id: 'l1', fromSymbolId: 'a', toSymbolId: 'b', fromPort: 'records', toPort: 'records' }
		]
	};

	assert.equal(
		linkExists(composition, { symbolId: 'a', port: 'records' }, { symbolId: 'b', port: 'records' }),
		true
	);
	// Same pair of symbols, different port pair: not the same edge.
	assert.equal(
		linkExists(composition, { symbolId: 'a', port: 'text' }, { symbolId: 'b', port: 'text' }),
		false
	);
});

test('wouldCycle rejects a self-link and a longer loop', () => {
	const composition: Composition = {
		...baseComposition(),
		links: [
			{ id: 'l1', fromSymbolId: 'a', toSymbolId: 'b', fromPort: '', toPort: '' },
			{ id: 'l2', fromSymbolId: 'b', toSymbolId: 'c', fromPort: '', toPort: '' }
		]
	};
	assert.equal(wouldCycle(composition, 'a', 'a'), true);
	assert.equal(wouldCycle(composition, 'c', 'a'), true, 'closing a -> b -> c -> a is a cycle');
	assert.equal(wouldCycle(composition, 'a', 'c'), false, 'a new forward edge is not a cycle');
});

test('feedback links are the return wires, not downstream tails', () => {
	const composition: Composition = {
		...baseComposition(),
		links: [
			{ id: 'z-forward', fromSymbolId: 'a', toSymbolId: 'b', fromPort: '', toPort: '' },
			{ id: 'a-return', fromSymbolId: 'b', toSymbolId: 'a', fromPort: '', toPort: '' },
			{ id: 'tail', fromSymbolId: 'b', toSymbolId: 'c', fromPort: '', toPort: '' }
		]
	};
	assert.deepEqual([...feedbackLinkIds(composition)], ['a-return']);
	const feedback = localDiagnostics(composition, [], false).filter((diagnostic) => diagnostic.code === 'feedback_routing_unavailable');
	assert.deepEqual(feedback.map((diagnostic) => diagnostic.anchor.linkId), ['a-return']);
});

test('inputAtCapacity is true only once a non-multiple input already has an incoming link', () => {
	const composition: Composition = {
		...baseComposition(),
		symbols: [
			{ id: 'compiler', kind: 'fact', label: 'Compiler', catalogRef: factCompiler.ref, annotation: '', settings: {} },
			{ id: 'store', kind: 'service', label: 'Store', catalogRef: factStore.ref, annotation: '', settings: {} }
		],
		links: [{ id: 'l1', fromSymbolId: 'x', toSymbolId: 'compiler', fromPort: 'records', toPort: 'records' }]
	};

	assert.equal(inputAtCapacity(composition, catalog, { symbolId: 'compiler', port: 'records' }), true);
	// The fact-store's "facts" input declares `multiple: true` — never at capacity.
	assert.equal(inputAtCapacity(composition, catalog, { symbolId: 'store', port: 'facts' }), false);
});

test('localDiagnostics only flags an unresolved catalog ref once the catalog has actually loaded', () => {
	const composition: Composition = {
		...baseComposition(),
		symbols: [
			{ id: 'a', kind: 'extractor', label: 'Gone', catalogRef: 'catalog/revoked', annotation: '', settings: {} }
		]
	};

	const cold = localDiagnostics(composition, [], false);
	assert.ok(
		!cold.some((d) => d.code === 'catalog_ref_unavailable'),
		'a catalog that has not loaded yet must not flag every symbol as unavailable'
	);

	const loaded = localDiagnostics(composition, catalog, true);
	assert.ok(loaded.some((d) => d.code === 'catalog_ref_unavailable'));
});

test('localDiagnostics flags a non-multiple input fed more than once', () => {
	const composition: Composition = {
		...baseComposition(),
		symbols: [
			{ id: 'e1', kind: 'extractor', label: 'E1', catalogRef: extractor.ref, annotation: '', settings: {} },
			{ id: 'e2', kind: 'extractor', label: 'E2', catalogRef: extractor.ref, annotation: '', settings: {} },
			{ id: 'compiler', kind: 'fact', label: 'Compiler', catalogRef: factCompiler.ref, annotation: '', settings: {} }
		],
		links: [
			{ id: 'l1', fromSymbolId: 'e1', toSymbolId: 'compiler', fromPort: 'records', toPort: 'records' },
			{ id: 'l2', fromSymbolId: 'e2', toSymbolId: 'compiler', fromPort: 'records', toPort: 'records' }
		]
	};

	const diagnostics = localDiagnostics(composition, catalog, true);
	assert.ok(diagnostics.some((d) => d.code === 'input_overconnected'));
});

test('symbolFromCatalog seeds only fields with a declared default, never inventing one', () => {
	const withDefault = entry('catalog/x', {
		settings: [
			setting('retention_days', { kind: 'number', defaultValue: 90 }),
			setting('sections', { kind: 'text_list', defaultValue: null })
		]
	});

	const symbol = symbolFromCatalog(withDefault);
	assert.equal(symbol.settings.retention_days, 90);
	assert.ok(
		!('sections' in symbol.settings),
		'a field with no declared default must start unset, not as an invented empty list'
	);
});

test('removeSymbol drops every link incident to the removed symbol, and no others', () => {
	const composition: Composition = {
		...baseComposition(),
		symbols: [
			{ id: 'a', kind: 'extractor', label: 'A', catalogRef: extractor.ref, annotation: '', settings: {} },
			{ id: 'b', kind: 'fact', label: 'B', catalogRef: factCompiler.ref, annotation: '', settings: {} },
			{ id: 'c', kind: 'service', label: 'C', catalogRef: factStore.ref, annotation: '', settings: {} }
		],
		links: [
			{ id: 'l1', fromSymbolId: 'a', toSymbolId: 'b', fromPort: 'records', toPort: 'records' },
			{ id: 'l2', fromSymbolId: 'b', toSymbolId: 'c', fromPort: 'facts', toPort: 'facts' }
		]
	};

	const next = removeSymbol(composition, 'b');
	assert.deepEqual(next.symbols.map((s) => s.id), ['a', 'c']);
	assert.equal(next.links.length, 0, 'both links touch b and must both be dropped');

	const removeLeaf = removeSymbol(composition, 'a');
	assert.equal(removeLeaf.links.length, 1, 'only the link touching a is dropped');
	assert.equal(removeLeaf.links[0].id, 'l2');
});

test('resolvePort resolves the sole port when none is named, and by name otherwise', () => {
	assert.equal(resolvePort(extractor, 'consumes', '')?.name, 'documents');
	assert.equal(resolvePort(extractor, 'produces', '')?.name, undefined, 'ambiguous with two outputs');
	assert.equal(resolvePort(extractor, 'produces', 'text')?.name, 'text');
});
