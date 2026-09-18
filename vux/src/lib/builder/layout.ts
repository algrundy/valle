// Canvas arrangement.
//
// The canvas reads left to right: sources on the left, whatever they finally
// produce on the right. Depth is the longest path to a symbol, so a piece
// never sits to the left of something feeding it, and vertical position is a
// tidy-tree pass — leaves take slots in draw order, parents centre over their
// children — which is what makes a fork look like a fork instead of a pair of
// crossing diagonals.
//
// Anything a person has dragged is pinned and left exactly where they put it;
// everything else re-flows when the graph changes. That split matters: adding
// a symbol upstream should tidy the parts nobody has taken ownership of, and
// disturb nothing they have.

import { feedbackLinkIds, type BuilderLink, type BuilderSymbol, type Composition, type Placement } from './model.ts';

export type PositionedSymbol = BuilderSymbol & { x: number; y: number; depth: number };

/** A fork marker: the small “＋” bubble where one symbol's output splits into
 *  several branches. It is drawn, never stored — it has no identity in the
 *  composition because it is not a thing anybody placed. */
export type Junction = { id: string; sourceId: string; x: number; y: number };

export type LaidOut = {
	symbols: PositionedSymbol[];
	junctions: Junction[];
	/** Column count, so the canvas can size itself to the graph. */
	depth: number;
};

const LEFT_MARGIN = 11;
const RIGHT_MARGIN = 12;
const TOP_MARGIN = 18;
const BOTTOM_MARGIN = 18;

export function layoutComposition(
	composition: Composition,
	layout: { placements: Placement[]; branchesReversed: boolean }
): LaidOut {
	const symbols = composition.symbols;
	if (symbols.length === 0) return { symbols: [], junctions: [], depth: 0 };

	const children = new Map<string, string[]>();
	const parents = new Map<string, string[]>();
	for (const symbol of symbols) {
		children.set(symbol.id, []);
		parents.set(symbol.id, []);
	}
	const feedback = feedbackLinkIds(composition);
	for (const link of composition.links) {
		if (feedback.has(link.id)) continue;
		children.get(link.fromSymbolId)?.push(link.toSymbolId);
		parents.get(link.toSymbolId)?.push(link.fromSymbolId);
	}

	const depthOf = computeDepths(symbols, parents);
	const maxDepth = Math.max(0, ...depthOf.values());

	// Draw order: walk from roots so siblings keep the order they were added,
	// which is what makes "Arrange branches" a predictable flip rather than a
	// reshuffle.
	const roots = symbols.filter((symbol) => (parents.get(symbol.id) ?? []).length === 0);
	const ordered = orderLeaves(roots, children, layout.branchesReversed);

	const slotOf = new Map<string, number>();
	ordered.forEach((id, index) => slotOf.set(id, index));

	// Parents centre over their children; anything unvisited keeps its slot.
	const rowOf = new Map<string, number>();
	function rowFor(id: string, seen: Set<string>): number {
		const cached = rowOf.get(id);
		if (cached !== undefined) return cached;
		if (seen.has(id)) return slotOf.get(id) ?? 0;
		seen.add(id);
		const kids = children.get(id) ?? [];
		const value =
			kids.length === 0
				? (slotOf.get(id) ?? 0)
				: kids.reduce((total, kid) => total + rowFor(kid, seen), 0) / kids.length;
		rowOf.set(id, value);
		return value;
	}
	for (const symbol of symbols) rowFor(symbol.id, new Set());

	const rows = [...rowOf.values()];
	const minRow = Math.min(...rows);
	const maxRow = Math.max(...rows);
	const rowSpan = maxRow - minRow || 1;

	const columnWidth = (100 - LEFT_MARGIN - RIGHT_MARGIN) / Math.max(1, maxDepth);
	const usableHeight = 100 - TOP_MARGIN - BOTTOM_MARGIN;

	const pinned = new Map(
		layout.placements.filter((placement) => placement.pinned).map((p) => [p.symbolId, p])
	);

	const positioned: PositionedSymbol[] = symbols.map((symbol) => {
		const held = pinned.get(symbol.id);
		if (held) {
			return { ...symbol, x: held.x, y: held.y, depth: depthOf.get(symbol.id) ?? 0 };
		}
		const depth = depthOf.get(symbol.id) ?? 0;
		const row = rowOf.get(symbol.id) ?? 0;
		return {
			...symbol,
			depth,
			x: LEFT_MARGIN + columnWidth * depth,
			// A single row sits on the centre line rather than at the top.
			y:
				rows.length <= 1 || rowSpan === 0
					? 50
					: TOP_MARGIN + ((row - minRow) / rowSpan) * usableHeight
		};
	});

	const byId = new Map(positioned.map((symbol) => [symbol.id, symbol]));
	const junctions: Junction[] = [];
	for (const symbol of positioned) {
		const kids = (children.get(symbol.id) ?? [])
			.map((id) => byId.get(id))
			.filter((kid): kid is PositionedSymbol => Boolean(kid));
		if (kids.length < 2) continue;
		const nearest = Math.min(...kids.map((kid) => kid.x));
		junctions.push({
			id: `junction_${symbol.id}`,
			sourceId: symbol.id,
			// Sits in the gap, biased toward the branch point rather than
			// centred, so the split reads as belonging to the source.
			x: symbol.x + (nearest - symbol.x) * 0.52,
			y: symbol.y
		});
	}

	return { symbols: positioned, junctions, depth: maxDepth + 1 };
}

/** Longest path from any root. Longest, not shortest, so a symbol fed by both
 *  a near and a far branch still sits after both of them. */
function computeDepths(
	symbols: BuilderSymbol[],
	parents: Map<string, string[]>
): Map<string, number> {
	const depths = new Map<string, number>();
	function resolve(id: string, seen: Set<string>): number {
		const cached = depths.get(id);
		if (cached !== undefined) return cached;
		// Defensive guard for malformed drafts. Feedback links are excluded
		// from the layout skeleton before this walk.
		if (seen.has(id)) return 0;
		seen.add(id);
		const feeders = parents.get(id) ?? [];
		const value =
			feeders.length === 0 ? 0 : 1 + Math.max(...feeders.map((parent) => resolve(parent, seen)));
		depths.set(id, value);
		return value;
	}
	for (const symbol of symbols) resolve(symbol.id, new Set());
	return depths;
}

/** Depth-first from the roots, emitting every symbol once in branch order. */
function orderLeaves(
	roots: BuilderSymbol[],
	children: Map<string, string[]>,
	reversed: boolean
): string[] {
	const emitted = new Set<string>();
	const order: string[] = [];
	function visit(id: string) {
		if (emitted.has(id)) return;
		emitted.add(id);
		const kids = children.get(id) ?? [];
		const walk = reversed ? [...kids].reverse() : kids;
		if (walk.length === 0) {
			order.push(id);
			return;
		}
		for (const kid of walk) visit(kid);
		order.push(id);
	}
	const startingPoints = reversed ? [...roots].reverse() : roots;
	for (const root of startingPoints) visit(root.id);
	return order;
}

/** A cubic curve that leaves its source horizontally and arrives horizontally,
 *  so branches separate cleanly and rejoin without a kink. */
export function linkPath(
	from: { x: number; y: number },
	to: { x: number; y: number }
): string {
	const dx = Math.max(6, (to.x - from.x) * 0.55);
	return `M ${from.x} ${from.y} C ${from.x + dx} ${from.y}, ${to.x - dx} ${to.y}, ${to.x} ${to.y}`;
}

/** Route a feedback link over the forward graph, so it reads as a return
 * path instead of a wire passing through intervening symbols. */
export function feedbackLinkPath(
	from: { x: number; y: number },
	to: { x: number; y: number }
): string {
	const rail = Math.max(3, Math.min(from.y, to.y) - 16);
	return `M ${from.x} ${from.y} C ${from.x + 8} ${rail}, ${to.x - 8} ${rail}, ${to.x} ${to.y}`;
}

/** Placements to persist. Only pinned symbols carry meaning; auto-arranged
 *  ones are recorded so a reopened draft looks identical, but they are not
 *  treated as decisions. */
export function placementsFrom(
	positioned: PositionedSymbol[],
	pinnedIds: Set<string>
): Placement[] {
	return positioned.map((symbol) => ({
		symbolId: symbol.id,
		x: symbol.x,
		y: symbol.y,
		pinned: pinnedIds.has(symbol.id)
	}));
}

export function linksWithEndpoints(
	links: BuilderLink[],
	positioned: PositionedSymbol[]
): { link: BuilderLink; from: PositionedSymbol; to: PositionedSymbol }[] {
	const byId = new Map(positioned.map((symbol) => [symbol.id, symbol]));
	const resolved: { link: BuilderLink; from: PositionedSymbol; to: PositionedSymbol }[] = [];
	for (const link of links) {
		const from = byId.get(link.fromSymbolId);
		const to = byId.get(link.toSymbolId);
		if (from && to) resolved.push({ link, from, to });
	}
	return resolved;
}
