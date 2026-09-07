// Client for the composer contract.
//
// Everything crossing this file is the drawing a person made. Nothing here
// builds source text, and nothing here knows what the server turns a
// composition into — the whole point of the contract is that the builder can
// stay ignorant of that and still be correct.
//
// Every call degrades the same way the rest of vux does: if vapi is
// unreachable the builder keeps working against a local catalog and a local
// dry run, and says so, rather than presenting an empty tool.

import { createClient } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { env } from '$env/dynamic/public';
import {
	CommitIntent as ApiCommitIntent,
	ComposerService,
	Severity as ApiSeverity,
	SettingKind as ApiSettingKind,
	SymbolKind as ApiSymbolKind,
	type Anchor as ApiAnchor,
	type Catalog as ApiCatalog,
	type CatalogEntry as ApiCatalogEntry,
	type CompositionDocument as ApiCompositionDocument,
	type CompositionPlan as ApiCompositionPlan,
	type Diagnostic as ApiDiagnostic
} from './gen/valle/v1/composer_pb';
import { FALLBACK_CATALOG } from '$lib/builder/catalog';
import {
	COMPOSITION_VERSION,
	localDiagnostics,
	type Anchor,
	type CanvasLayout,
	type CatalogEntry,
	type Composition,
	type CompositionPlan,
	type Diagnostic,
	type SettingKind,
	type SettingValue,
	type Severity,
	type SymbolKind
} from '$lib/builder/model';

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const composerClient = createClient(ComposerService, transport);

export type Live<T> = T & { live: boolean };

export type SaveOutcome = {
	revision: bigint;
	conflict: boolean;
	current: { composition: Composition; layout: CanvasLayout; revision: bigint } | null;
	live: boolean;
};

export type CommitOutcome = {
	accepted: boolean;
	plan: CompositionPlan;
	deploymentId: string;
	executionId: string;
	replayed: boolean;
	live: boolean;
};

export type CommitKind = 'deploy' | 'redeploy' | 'retire';

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

export async function loadCatalog(spaceId: string): Promise<Live<{ entries: CatalogEntry[] }>> {
	try {
		const response = await composerClient.getCatalog({ spaceId });
		return { entries: convertCatalog(response), live: true };
	} catch (error) {
		console.warn('vapi unavailable; using the local palette', error);
		return { entries: FALLBACK_CATALOG, live: false };
	}
}

export async function loadComposition(
	spaceId: string,
	compositionId: string
): Promise<Live<{ composition: Composition; layout: CanvasLayout; revision: bigint }> | null> {
	try {
		const response = await composerClient.loadComposition({ spaceId, compositionId });
		return { ...convertDocument(response, spaceId, compositionId), live: true };
	} catch (error) {
		console.warn(`no saved composition for "${compositionId}"`, error);
		return null;
	}
}

export async function saveComposition(
	composition: Composition,
	layout: CanvasLayout,
	baseRevision: bigint
): Promise<SaveOutcome> {
	try {
		const response = await composerClient.saveComposition({
			composition: toApiComposition(composition),
			layout: {
				placements: layout.placements.map((placement) => ({
					symbolId: placement.symbolId,
					x: placement.x,
					y: placement.y,
					pinned: placement.pinned
				})),
				branchesReversed: layout.branchesReversed
			},
			baseRevision
		});
		return {
			revision: response.revision,
			conflict: response.conflict,
			current: response.current
				? convertDocument(response.current, composition.spaceId, composition.compositionId)
				: null,
			live: true
		};
	} catch (error) {
		console.warn('vapi unavailable; draft not persisted', error);
		return { revision: baseRevision, conflict: false, current: null, live: false };
	}
}

/** Dry run. Identical resolution to a commit, minus the write. */
export async function planComposition(
	composition: Composition,
	catalog: CatalogEntry[]
): Promise<Live<CompositionPlan>> {
	try {
		const response = await composerClient.planComposition({
			composition: toApiComposition(composition)
		});
		return { ...convertPlan(response), live: true };
	} catch (error) {
		console.warn('vapi unavailable; showing a local dry run only', error);
		return { ...localPlan(composition, catalog), live: false };
	}
}

export async function commitComposition(
	composition: Composition,
	kind: CommitKind,
	requestKey: string,
	expectedCompositionDigest: string
): Promise<CommitOutcome> {
	try {
		const response = await composerClient.commitComposition({
			composition: toApiComposition(composition),
			intent: commitIntent(kind),
			requestKey,
			expectedCompositionDigest
		});
		return {
			accepted: response.accepted,
			plan: response.plan ? convertPlan(response.plan) : emptyPlan(),
			deploymentId: response.deploymentId,
			executionId: response.executionId,
			replayed: response.replayed,
			live: true
		};
	} catch (error) {
		console.warn('vapi unavailable; nothing was deployed', error);
		return {
			accepted: false,
			plan: emptyPlan([
				{
					code: 'offline',
					message: 'vapi is unreachable, so nothing was deployed.',
					severity: 'error',
					anchor: { kind: 'composition' },
					remedy: 'Start vapi and try again.'
				}
			]),
			deploymentId: '',
			executionId: '',
			replayed: false,
			live: false
		};
	}
}

// ---------------------------------------------------------------------------
// Model → wire
// ---------------------------------------------------------------------------

function toApiComposition(composition: Composition) {
	return {
		compositionVersion: COMPOSITION_VERSION,
		spaceId: composition.spaceId,
		compositionId: composition.compositionId,
		title: composition.title,
		symbols: composition.symbols.map((symbol) => ({
			id: symbol.id,
			kind: toApiSymbolKind(symbol.kind),
			label: symbol.label,
			catalogRef: symbol.catalogRef,
			annotation: symbol.annotation,
			settings: toStruct(symbol.settings)
		})),
		links: composition.links.map((link) => ({
			id: link.id,
			fromSymbolId: link.fromSymbolId,
			toSymbolId: link.toSymbolId,
			fromPort: link.fromPort,
			toPort: link.toPort
		})),
		settings: toStruct(composition.settings)
	};
}

function toApiSymbolKind(kind: SymbolKind): ApiSymbolKind {
	switch (kind) {
		case 'target':
			return ApiSymbolKind.TARGET;
		case 'extractor':
			return ApiSymbolKind.EXTRACTOR;
		case 'fact':
			return ApiSymbolKind.FACT;
		case 'indexer':
			return ApiSymbolKind.INDEXER;
		default:
			return ApiSymbolKind.SERVICE;
	}
}

function commitIntent(kind: CommitKind): ApiCommitIntent {
	switch (kind) {
		case 'redeploy':
			return ApiCommitIntent.REDEPLOY;
		case 'retire':
			return ApiCommitIntent.RETIRE;
		default:
			return ApiCommitIntent.DEPLOY;
	}
}

/** google.protobuf.Struct in init form. Settings are shallow by construction
 *  — a setting that needed nesting would be a catalog entry of its own. */
function toStruct(values: Record<string, SettingValue>) {
	const fields: Record<string, unknown> = {};
	for (const [key, value] of Object.entries(values)) {
		fields[key] = toValue(value);
	}
	return { fields };
}

function toValue(value: SettingValue): unknown {
	if (typeof value === 'number') return { kind: { case: 'numberValue', value } };
	if (typeof value === 'boolean') return { kind: { case: 'boolValue', value } };
	if (Array.isArray(value)) {
		return {
			kind: {
				case: 'listValue',
				value: { values: value.map((item) => ({ kind: { case: 'stringValue', value: item } })) }
			}
		};
	}
	return { kind: { case: 'stringValue', value } };
}

// ---------------------------------------------------------------------------
// Wire → model
// ---------------------------------------------------------------------------

function convertCatalog(catalog: ApiCatalog): CatalogEntry[] {
	return catalog.entries.map(convertEntry);
}

function convertEntry(entry: ApiCatalogEntry): CatalogEntry {
	return {
		ref: entry.ref,
		label: entry.label,
		summary: entry.summary,
		kind: fromApiSymbolKind(entry.kind),
		consumes: entry.consumes.map((port) => ({
			name: port.name,
			label: port.label,
			carries: port.carries,
			required: port.required
		})),
		produces: entry.produces.map((port) => ({
			name: port.name,
			label: port.label,
			carries: port.carries,
			required: port.required
		})),
		settings: entry.settings.map((field) => ({
			name: field.name,
			label: field.label,
			kind: fromApiSettingKind(field.kind),
			required: field.required,
			help: field.help,
			choices: field.choices
		})),
		available: entry.available,
		unavailableReason: entry.unavailableReason
	};
}

function convertDocument(
	document: ApiCompositionDocument,
	spaceId: string,
	compositionId: string
): { composition: Composition; layout: CanvasLayout; revision: bigint } {
	const api = document.composition;
	const composition: Composition = {
		compositionVersion: api?.compositionVersion ?? COMPOSITION_VERSION,
		spaceId: api?.spaceId || spaceId,
		compositionId: api?.compositionId || compositionId,
		title: api?.title ?? '',
		symbols: (api?.symbols ?? []).map((symbol) => ({
			id: symbol.id,
			kind: fromApiSymbolKind(symbol.kind),
			label: symbol.label,
			catalogRef: symbol.catalogRef,
			annotation: symbol.annotation,
			settings: fromStruct(symbol.settings)
		})),
		links: (api?.links ?? []).map((link) => ({
			id: link.id,
			fromSymbolId: link.fromSymbolId,
			toSymbolId: link.toSymbolId,
			fromPort: link.fromPort,
			toPort: link.toPort
		})),
		settings: fromStruct(api?.settings)
	};
	return {
		composition,
		layout: {
			placements: (document.layout?.placements ?? []).map((placement) => ({
				symbolId: placement.symbolId,
				x: placement.x,
				y: placement.y,
				pinned: placement.pinned
			})),
			branchesReversed: document.layout?.branchesReversed ?? false
		},
		revision: document.revision
	};
}

function convertPlan(plan: ApiCompositionPlan): CompositionPlan {
	return {
		deployable: plan.deployable,
		diagnostics: plan.diagnostics.map(convertDiagnostic),
		compositionDigest: plan.compositionDigest,
		catalogDigest: plan.catalogDigest,
		paths: plan.paths.map((path) => ({
			id: path.id,
			symbolIds: path.symbolIds,
			terminalLabel: path.terminalLabel
		})),
		units: plan.units.map((unit) => ({
			id: unit.id,
			label: unit.label,
			symbolIds: unit.symbolIds,
			resident: unit.resident,
			replicas: unit.replicas
		})),
		summary: {
			symbolCount: plan.summary?.symbolCount ?? 0,
			blueprintCount: plan.summary?.blueprintCount ?? 0,
			parallelPathCount: plan.summary?.parallelPathCount ?? 0,
			unitCount: plan.summary?.unitCount ?? 0
		}
	};
}

function convertDiagnostic(diagnostic: ApiDiagnostic): Diagnostic {
	return {
		code: diagnostic.code,
		message: diagnostic.message,
		severity: fromApiSeverity(diagnostic.severity),
		anchor: convertAnchor(diagnostic.anchor),
		remedy: diagnostic.remedy
	};
}

function convertAnchor(anchor: ApiAnchor | undefined): Anchor {
	if (!anchor) return { kind: 'composition' };
	switch (anchor.target.case) {
		case 'symbolId':
			return { kind: 'symbol', symbolId: anchor.target.value };
		case 'linkId':
			return { kind: 'link', linkId: anchor.target.value };
		case 'settingName':
			return {
				kind: 'setting',
				symbolId: anchor.symbolIdForSetting,
				settingName: anchor.target.value
			};
		default:
			return { kind: 'composition' };
	}
}

function fromApiSymbolKind(kind: ApiSymbolKind): SymbolKind {
	switch (kind) {
		case ApiSymbolKind.TARGET:
			return 'target';
		case ApiSymbolKind.EXTRACTOR:
			return 'extractor';
		case ApiSymbolKind.FACT:
			return 'fact';
		case ApiSymbolKind.INDEXER:
			return 'indexer';
		default:
			return 'service';
	}
}

function fromApiSettingKind(kind: ApiSettingKind): SettingKind {
	switch (kind) {
		case ApiSettingKind.NUMBER:
			return 'number';
		case ApiSettingKind.TOGGLE:
			return 'toggle';
		case ApiSettingKind.CHOICE:
			return 'choice';
		case ApiSettingKind.TEXT_LIST:
			return 'text_list';
		default:
			return 'text';
	}
}

function fromApiSeverity(severity: ApiSeverity): Severity {
	if (severity === ApiSeverity.ERROR) return 'error';
	if (severity === ApiSeverity.WARNING) return 'warning';
	return 'info';
}

function fromStruct(struct: { fields?: Record<string, unknown> } | undefined) {
	const values: Record<string, SettingValue> = {};
	for (const [key, raw] of Object.entries(struct?.fields ?? {})) {
		const kind = (raw as { kind?: { case?: string; value?: unknown } })?.kind;
		if (!kind?.case) continue;
		if (kind.case === 'numberValue') values[key] = Number(kind.value);
		else if (kind.case === 'boolValue') values[key] = Boolean(kind.value);
		else if (kind.case === 'stringValue') values[key] = String(kind.value);
		else if (kind.case === 'listValue') {
			const list = (kind.value as { values?: { kind?: { value?: unknown } }[] })?.values ?? [];
			values[key] = list.map((item) => String(item?.kind?.value ?? ''));
		}
	}
	return values;
}

// ---------------------------------------------------------------------------
// Offline dry run
// ---------------------------------------------------------------------------

function emptyPlan(diagnostics: Diagnostic[] = []): CompositionPlan {
	return {
		deployable: false,
		diagnostics,
		compositionDigest: '',
		catalogDigest: '',
		paths: [],
		units: [],
		summary: { symbolCount: 0, blueprintCount: 0, parallelPathCount: 0, unitCount: 0 }
	};
}

/** A dry run the client can do on its own: structural checks and the path
 *  shape. It never reports `deployable: true` — only the server can say
 *  that, and a builder that claims otherwise offline is lying. */
function localPlan(composition: Composition, catalog: CatalogEntry[]): CompositionPlan {
	const diagnostics = localDiagnostics(composition, catalog);
	const outgoing = new Map<string, string[]>();
	const incoming = new Map<string, string[]>();
	for (const symbol of composition.symbols) {
		outgoing.set(symbol.id, []);
		incoming.set(symbol.id, []);
	}
	for (const link of composition.links) {
		outgoing.get(link.fromSymbolId)?.push(link.toSymbolId);
		incoming.get(link.toSymbolId)?.push(link.fromSymbolId);
	}

	const labelOf = new Map(composition.symbols.map((symbol) => [symbol.id, symbol.label]));
	const roots = composition.symbols.filter((symbol) => (incoming.get(symbol.id) ?? []).length === 0);
	const paths: CompositionPlan['paths'] = [];
	for (const root of roots) {
		walk(root.id, [], outgoing, (chain) => {
			paths.push({
				id: `path_${paths.length + 1}`,
				symbolIds: chain,
				terminalLabel: labelOf.get(chain[chain.length - 1]) ?? ''
			});
		});
	}

	const resident = composition.symbols.filter((symbol) => symbol.kind === 'service');
	const work = composition.symbols.filter((symbol) => symbol.kind !== 'service');

	return {
		deployable: false,
		diagnostics,
		compositionDigest: '',
		catalogDigest: '',
		paths,
		units: [
			...work.map((symbol) => ({
				id: `unit_${symbol.id}`,
				label: symbol.label,
				symbolIds: [symbol.id],
				resident: false,
				replicas: 1
			})),
			...resident.map((symbol) => ({
				id: `unit_${symbol.id}`,
				label: symbol.label,
				symbolIds: [symbol.id],
				resident: true,
				replicas: 1
			}))
		],
		summary: {
			symbolCount: composition.symbols.length,
			blueprintCount: new Set(composition.links.map((link) => link.fromPort || 'default')).size,
			parallelPathCount: paths.length,
			unitCount: composition.symbols.length
		}
	};
}

function walk(
	id: string,
	trail: string[],
	outgoing: Map<string, string[]>,
	emit: (chain: string[]) => void
) {
	const chain = [...trail, id];
	const next = outgoing.get(id) ?? [];
	if (next.length === 0) {
		emit(chain);
		return;
	}
	for (const child of next) {
		if (chain.includes(child)) continue;
		walk(child, chain, outgoing, emit);
	}
}
