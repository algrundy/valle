import test from 'node:test';
import assert from 'node:assert/strict';
import { feedbackLinkPath, layoutComposition } from '../src/lib/builder/layout.ts';
import { emptyComposition, type BuilderSymbol, type Composition } from '../src/lib/builder/model.ts';

function symbol(id: string): BuilderSymbol {
	return { id, kind: 'extractor', label: id, catalogRef: id, annotation: '', settings: {} };
}

test('a feedback link does not distort the forward layout', () => {
	const composition: Composition = {
		...emptyComposition('space', 'world', 'Loop'),
		symbols: [symbol('a'), symbol('b'), symbol('c')],
		links: [
			{ id: 'l1', fromSymbolId: 'a', toSymbolId: 'b', fromPort: '', toPort: '' },
			{ id: 'l2', fromSymbolId: 'b', toSymbolId: 'a', fromPort: '', toPort: '' },
			{ id: 'l3', fromSymbolId: 'b', toSymbolId: 'c', fromPort: '', toPort: '' }
		]
	};
	const layout = layoutComposition(composition, { placements: [], branchesReversed: false });
	const positions = new Map(layout.symbols.map((item) => [item.id, item]));
	assert.ok(positions.get('a')!.x < positions.get('b')!.x);
	assert.ok(positions.get('b')!.x < positions.get('c')!.x);
	assert.equal(layout.depth, 3);
	assert.match(feedbackLinkPath(positions.get('b')!, positions.get('a')!), /^M /);
});
