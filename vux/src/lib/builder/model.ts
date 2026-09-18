// The builder's client-side model.
//
// This is the vocabulary a person building a system actually uses: symbols
// they place, links they draw, ports those links attach to. There is no
// source text here and no tree that stands in for one — the canvas sends the
// drawing and the server decides what it means.

export type SymbolKind = 'target' | 'extractor' | 'fact' | 'indexer' | 'service';

export const SYMBOL_KINDS: SymbolKind[] = ['target', 'extractor', 'fact', 'indexer', 'service'];

/** The caption under a symbol, and the word used everywhere in the UI. */
export const KIND_LABEL: Record<SymbolKind, string> = {
	target: 'Target',
	extractor: 'Extractor',
	fact: 'Fact',
	indexer: 'Indexer',
	service: 'Service'
};

/** Colour is a reinforcement of the shape and caption, never the only cue. */
export const KIND_COLOR: Record<SymbolKind, string> = {
	target: 'var(--role-ingest)',
	extractor: 'var(--palette-orange)',
	fact: 'var(--role-fact)',
	indexer: 'var(--role-index)',
	service: 'var(--palette-orange)'
};

export type SettingKind = 'text' | 'number' | 'toggle' | 'choice' | 'text_list';

export type SettingApplyMode = 'invocation' | 'startup' | 'deployment';

export type SettingField = {
	name: string;
	label: string;
	kind: SettingKind;
	required: boolean;
	help: string;
	choices: string[];
	/** The value a symbol starts with when placed. Null means the release
	 *  declared no default — the client must never invent one (0, false, an
	 *  empty list, or the first choice). */
	defaultValue: SettingValue | null;
	/** Must never be echoed back in a diagnostic, notice, or log; render
	 *  behind a secret control. */
	sensitive: boolean;
	applyMode: SettingApplyMode;
};

export type Port = {
	name: string;
	label: string;
	/** The exact contract identity this port carries — compared, never
	 *  parsed. Presentation text lives in `label`/`description`. */
	carries: string;
	required: boolean;
	/** Whether more than one link may terminate at (input) or leave
	 *  (output) this port. A non-multiple input accepts one incoming link. */
	multiple: boolean;
	description: string;
};

export type CatalogEntry = {
	ref: string;
	label: string;
	summary: string;
	kind: SymbolKind;
	consumes: Port[];
	produces: Port[];
	settings: SettingField[];
	available: boolean;
	unavailableReason: string;
	version: string;
	tags: string[];
};

export type SettingValue = string | number | boolean | string[];

export type BuilderSymbol = {
	id: string;
	kind: SymbolKind;
	label: string;
	catalogRef: string;
	annotation: string;
	settings: Record<string, SettingValue>;
};

export type BuilderLink = {
	id: string;
	fromSymbolId: string;
	toSymbolId: string;
	fromPort: string;
	toPort: string;
};

/** A specific port on a specific symbol — never coordinates, never a DOM id.
 *  This is what a link-drawing gesture actually carries. */
export type LinkEndpoint = { symbolId: string; port: string };

export type ConnectRequest = { from: LinkEndpoint; to: LinkEndpoint };

export type PortDirection = 'in' | 'out';

/** The key a port's DOM handle and its measured anchor are stored under.
 *  Purely a lookup key — never persisted, never sent to the server. */
export function portAnchorKey(symbolId: string, direction: PortDirection, port: string): string {
	return `${symbolId}:${direction}:${port}`;
}

export type Placement = { symbolId: string; x: number; y: number; pinned: boolean };

export type Composition = {
	compositionVersion: number;
	spaceId: string;
	compositionId: string;
	title: string;
	symbols: BuilderSymbol[];
	links: BuilderLink[];
	settings: Record<string, SettingValue>;
};

export type CanvasLayout = {
	placements: Placement[];
	branchesReversed: boolean;
};

export type Severity = 'info' | 'warning' | 'error';

export type Anchor = {
	kind: 'symbol' | 'link' | 'setting' | 'composition';
	symbolId?: string;
	linkId?: string;
	settingName?: string;
};

export type Diagnostic = {
	code: string;
	message: string;
	severity: Severity;
	anchor: Anchor;
	remedy: string;
};

export type PlanPath = { id: string; symbolIds: string[]; terminalLabel: string };

export type PlanUnit = {
	id: string;
	label: string;
	symbolIds: string[];
	resident: boolean;
	replicas: number;
};

export type CompositionPlan = {
	deployable: boolean;
	diagnostics: Diagnostic[];
	compositionDigest: string;
	catalogDigest: string;
	paths: PlanPath[];
	units: PlanUnit[];
	summary: {
		symbolCount: number;
		blueprintCount: number;
		parallelPathCount: number;
		unitCount: number;
	};
};

export const COMPOSITION_VERSION = 1;

/** Stable ids the server never parses; they exist so diagnostics and plan
 *  entries can point back at the exact ring on the canvas. */
export function newId(prefix: string): string {
	const random =
		typeof crypto !== 'undefined' && 'randomUUID' in crypto
			? crypto.randomUUID().slice(0, 8)
			: Math.random().toString(36).slice(2, 10);
	return `${prefix}_${random}`;
}

export function emptyComposition(spaceId: string, compositionId: string, title: string): Composition {
	return {
		compositionVersion: COMPOSITION_VERSION,
		spaceId,
		compositionId,
		title,
		symbols: [],
		links: [],
		settings: {}
	};
}

/** A symbol carries only the settings its schema declares a real default
 *  for. A field with no declared default starts unset — never coerced to 0,
 *  false, an empty list, or the first choice — so `localDiagnostics` can
 *  tell "the person hasn't answered yet" from "the person picked zero." */
export function symbolFromCatalog(entry: CatalogEntry): BuilderSymbol {
	const settings: Record<string, SettingValue> = {};
	for (const field of entry.settings) {
		if (field.defaultValue !== null && field.defaultValue !== undefined) {
			settings[field.name] = field.defaultValue;
		}
	}
	return {
		id: newId('sym'),
		kind: entry.kind,
		label: entry.label,
		catalogRef: entry.ref,
		annotation: '',
		settings
	};
}

export function findEntry(catalog: CatalogEntry[], ref: string): CatalogEntry | undefined {
	return catalog.find((entry) => entry.ref === ref);
}

/** The port a new link should use when the endpoint exposes exactly one —
 *  the common case, and the one where asking the person would be noise. */
export function soleProducedPort(entry: CatalogEntry | undefined): string {
	return entry?.produces.length === 1 ? entry.produces[0].name : '';
}

export function soleConsumedPort(entry: CatalogEntry | undefined): string {
	return entry?.consumes.length === 1 ? entry.consumes[0].name : '';
}

export function resolvePort(
	entry: CatalogEntry | undefined,
	direction: 'consumes' | 'produces',
	name: string
): Port | undefined {
	if (!entry) return undefined;
	const ports = entry[direction];
	if (name) return ports.find((port) => port.name === name);
	return ports.length === 1 ? ports[0] : undefined;
}

/** Edge identity mirrors the server's: `(from symbol, from port, to symbol,
 *  to port)`. Two links between the same pair of symbols are only the same
 *  edge when they also use the same pair of ports. */
export function linkExists(
	composition: Composition,
	from: LinkEndpoint,
	to: LinkEndpoint
): boolean {
	return composition.links.some(
		(link) =>
			link.fromSymbolId === from.symbolId &&
			link.fromPort === from.port &&
			link.toSymbolId === to.symbolId &&
			link.toPort === to.port
	);
}

/** True once a non-`multiple` input already has an incoming link — from any
 *  source, not just the one about to be drawn. A `multiple` input, or one
 *  whose port can't be resolved yet, is never at capacity. */
export function inputAtCapacity(
	composition: Composition,
	catalog: CatalogEntry[],
	to: LinkEndpoint
): boolean {
	const symbol = composition.symbols.find((item) => item.id === to.symbolId);
	const entry = symbol ? findEntry(catalog, symbol.catalogRef) : undefined;
	const port = resolvePort(entry, 'consumes', to.port);
	if (!port || port.multiple) return false;
	return composition.links.some(
		(link) => link.toSymbolId === to.symbolId && (link.toPort === port.name || (!link.toPort && !to.port))
	);
}

/** Rejects a link that would close a loop. Cycles are a property of symbol
 *  reachability, not of any one port pair, so this stays symbol-level — the
 *  server would refuse it too, but refusing at the moment of the drag is the
 *  difference between a rule and a lecture. */
export function wouldCycle(composition: Composition, fromId: string, toId: string): boolean {
	if (fromId === toId) return true;
	const outgoing = new Map<string, string[]>();
	for (const link of composition.links) {
		const bucket = outgoing.get(link.fromSymbolId);
		if (bucket) bucket.push(link.toSymbolId);
		else outgoing.set(link.fromSymbolId, [link.toSymbolId]);
	}
	const seen = new Set<string>();
	const stack = [toId];
	while (stack.length > 0) {
		const current = stack.pop() as string;
		if (current === fromId) return true;
		if (seen.has(current)) continue;
		seen.add(current);
		stack.push(...(outgoing.get(current) ?? []));
	}
	return false;
}

/** Pick the links that close a cycle in drawing order. The remaining
 * links form the forward skeleton used for layout and path summaries; every
 * link remains part of the saved composition and is still drawn. */
export function feedbackLinkIds(composition: Composition): Set<string> {
	const forward: Composition = { ...composition, links: [] };
	const feedback = new Set<string>();
	for (const link of composition.links) {
		if (wouldCycle(forward, link.fromSymbolId, link.toSymbolId)) {
			feedback.add(link.id);
		} else {
			forward.links.push(link);
		}
	}
	return feedback;
}

export function removeSymbol(composition: Composition, symbolId: string): Composition {
	return {
		...composition,
		symbols: composition.symbols.filter((symbol) => symbol.id !== symbolId),
		links: composition.links.filter(
			(link) => link.fromSymbolId !== symbolId && link.toSymbolId !== symbolId
		)
	};
}

/** Client-side checks that mirror what a plan will say, so the canvas can
 *  mark a symbol the moment it becomes wrong instead of at the next round
 *  trip. The server remains the authority; this never gates Deploy on its
 *  own opinion.
 *
 *  `catalogReady` distinguishes "the catalog loaded and this ref really
 *  isn't in it" from "the catalog hasn't loaded (or is down) so nothing can
 *  be said about any ref yet" — without it, a cold load or an outage would
 *  wrongly flag every placed symbol as unavailable. */
export function localDiagnostics(
	composition: Composition,
	catalog: CatalogEntry[],
	catalogReady: boolean
): Diagnostic[] {
	const diagnostics: Diagnostic[] = [];

	if (composition.symbols.length === 0) {
		diagnostics.push({
			code: 'empty_composition',
			message: 'Nothing has been placed yet.',
			severity: 'info',
			anchor: { kind: 'composition' },
			remedy: 'Add a root to begin.'
		});
	}

	for (const symbol of composition.symbols) {
		if (!symbol.catalogRef) {
			diagnostics.push({
				code: 'unfilled_symbol',
				message: `“${symbol.label}” has no source chosen.`,
				severity: 'error',
				anchor: { kind: 'symbol', symbolId: symbol.id },
				remedy: 'Pick what this symbol runs in the inspector.'
			});
			continue;
		}
		const entry = findEntry(catalog, symbol.catalogRef);
		if (!entry) {
			if (catalogReady) {
				diagnostics.push({
					code: 'catalog_ref_unavailable',
					message: `“${symbol.label}” runs a component that is no longer in the catalog.`,
					severity: 'error',
					anchor: { kind: 'symbol', symbolId: symbol.id },
					remedy: 'It may have been revoked or removed. Replace it before deploying.'
				});
			}
			continue;
		}

		for (const field of entry.settings) {
			if (!field.required) continue;
			const value = symbol.settings[field.name];
			const missing =
				value === undefined ||
				value === '' ||
				(Array.isArray(value) && value.length === 0);
			if (missing) {
				diagnostics.push({
					code: 'missing_setting',
					message: `“${symbol.label}” needs ${field.label.toLowerCase()}.`,
					severity: 'error',
					anchor: { kind: 'setting', symbolId: symbol.id, settingName: field.name },
					remedy: field.help
				});
			}
		}

		for (const port of entry.consumes) {
			const feeds = composition.links.filter(
				(link) => link.toSymbolId === symbol.id && (link.toPort === port.name || !link.toPort)
			);
			if (port.required && feeds.length === 0) {
				diagnostics.push({
					code: 'unfed_input',
					message: `“${symbol.label}” has nothing feeding ${port.label.toLowerCase()}.`,
					severity: 'error',
					anchor: { kind: 'symbol', symbolId: symbol.id },
					remedy: `Connect something that produces ${port.carries}.`
				});
			}
			if (!port.multiple && feeds.length > 1) {
				diagnostics.push({
					code: 'input_overconnected',
					message: `“${symbol.label}” only accepts one connection into ${port.label.toLowerCase()}.`,
					severity: 'error',
					anchor: { kind: 'symbol', symbolId: symbol.id },
					remedy: 'Remove one of the connections.'
				});
			}
		}
	}

	for (const linkId of feedbackLinkIds(composition)) {
		diagnostics.push({
			code: 'feedback_routing_unavailable',
			message: 'This return connection cannot run yet.',
			severity: 'error',
			anchor: { kind: 'link', linkId },
			remedy: 'Keep it in the draft; deployment needs an output router with exact deduplication and an iteration limit.'
		});
	}

	return diagnostics;
}

export function worstSeverity(diagnostics: Diagnostic[]): Severity | null {
	if (diagnostics.some((diagnostic) => diagnostic.severity === 'error')) return 'error';
	if (diagnostics.some((diagnostic) => diagnostic.severity === 'warning')) return 'warning';
	if (diagnostics.length > 0) return 'info';
	return null;
}

export function diagnosticsForSymbol(diagnostics: Diagnostic[], symbolId: string): Diagnostic[] {
	return diagnostics.filter((diagnostic) => diagnostic.anchor.symbolId === symbolId);
}
