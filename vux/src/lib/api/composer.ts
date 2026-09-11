// Client for the composer contract.
//
// Everything crossing this file is the drawing a person made. Nothing here
// builds source text, and nothing here knows what the server turns a
// composition into — the whole point of the contract is that the builder can
// stay ignorant of that and still be correct.
//
// The catalog is the one call that must never lie by omission: if vapi is
// unreachable, `loadCatalog` says so plainly instead of quietly substituting
// a local palette. The only local palette that exists is `DEMO_CATALOG`
// (`$lib/builder/demo.ts`), and it is reachable only when the app is built
// with `PUBLIC_VUX_DEMO_MODE` set — never as a silent fallback.

import { createClient, ConnectError } from '@connectrpc/connect';
import type { JsonObject } from '@bufbuild/protobuf';
import type { Value as ApiValue } from '@bufbuild/protobuf/wkt';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { env } from '$env/dynamic/public';
import {
	CommitIntent as ApiCommitIntent,
	ComposerService,
	Severity as ApiSeverity,
	SettingApplyMode as ApiSettingApplyMode,
	SettingKind as ApiSettingKind,
	SymbolKind as ApiSymbolKind,
	type Anchor as ApiAnchor,
	type CatalogEntry as ApiCatalogEntry,
	type CompositionDocument as ApiCompositionDocument,
	type CompositionPlan as ApiCompositionPlan,
	type Diagnostic as ApiDiagnostic,
	type Port as ApiPort
} from './gen/valle/v1/composer_pb';
import { DEMO_CATALOG } from '$lib/builder/demo';
import {
	COMPOSITION_VERSION,
	localDiagnostics,
	type Anchor,
	type CanvasLayout,
	type CatalogEntry,
	type Composition,
	type CompositionPlan,
	type Diagnostic,
	type Port,
	type SettingApplyMode,
	type SettingField,
	type SettingKind,
	type SettingValue,
	type Severity,
	type SymbolKind
} from '$lib/builder/model';

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const composerClient = createClient(ComposerService, transport);

/** Demo mode is an explicit, visible, non-deployable stand-in for a live
 *  backend — never a silent substitute during an outage. See `demo.ts`. */
export function isDemoMode(): boolean {
	return env.PUBLIC_VUX_DEMO_MODE === '1' || env.PUBLIC_VUX_DEMO_MODE === 'true';
}

export type Live<T> = T & { live: boolean };

/** The catalog either loaded from a live VAPI, or it did not — there is no
 *  third option where a fixed local palette quietly stands in. `reason` is
 *  the raw connect-error message/code; VAPI does not yet return structured
 *  gRPC error details for this (tracked in `docs/vapi-todo.md`), so this is
 *  an honest interim string, not something this file parses for meaning. */
export type CatalogLoad =
	| { status: 'ready'; entries: CatalogEntry[]; catalogDigest: string }
	| { status: 'unavailable'; reason: string };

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
	submissionId: string;
	submissionStatus: string;
	replayed: boolean;
	live: boolean;
};

export type CommitKind = 'deploy' | 'redeploy' | 'retire';

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

export async function loadCatalog(spaceId: string): Promise<CatalogLoad> {
	if (isDemoMode()) {
		return { status: 'ready', entries: DEMO_CATALOG, catalogDigest: 'demo' };
	}
	try {
		const response = await composerClient.getCatalog({ spaceId });
		return {
			status: 'ready',
			entries: response.entries.map(convertEntry),
			catalogDigest: response.catalogDigest
		};
	} catch (error) {
		console.warn('vapi catalog unavailable', error);
		return { status: 'unavailable', reason: ConnectError.from(error).message };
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
	catalog: CatalogEntry[],
	catalogReady: boolean
): Promise<Live<CompositionPlan>> {
	try {
		const response = await composerClient.planComposition({
			composition: toApiComposition(composition)
		});
		return { ...convertPlan(response), live: true };
	} catch (error) {
		console.warn('vapi unavailable; showing a local dry run only', error);
		return { ...localPlan(composition, catalog, catalogReady), live: false };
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
			submissionId: response.submissionId,
			submissionStatus: response.submissionStatus,
			replayed: response.replayed,
			live: true
		};
	} catch (error) {
		console.warn('composition submission was not confirmed', error);
		return {
			accepted: false,
			plan: emptyPlan([
				{
					code: 'submission_unconfirmed',
					message: ConnectError.from(error).rawMessage,
					severity: 'error',
					anchor: { kind: 'composition' },
					remedy: 'Submission was not confirmed. Retry Deploy with the same drawing; the request key is preserved to avoid duplicates.'
				}
			]),
			deploymentId: '',
			executionId: '',
			submissionId: '',
			submissionStatus: '',
			replayed: false,
			live: false
		};
	}
}

export async function getCompositionSubmission(spaceId: string, submissionId: string) {
	return composerClient.getCompositionSubmission({ spaceId, submissionId });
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

/** Protobuf-ES v2 maps Struct directly to JSON, unlike Rust's prost types. */
function toStruct(values: Record<string, SettingValue>): JsonObject {
	return { ...values };
}

// ---------------------------------------------------------------------------
// Wire → model
// ---------------------------------------------------------------------------

function convertEntry(entry: ApiCatalogEntry): CatalogEntry {
	return {
		ref: entry.ref,
		label: entry.label,
		summary: entry.summary,
		kind: fromApiSymbolKind(entry.kind),
		consumes: entry.consumes.map(convertPort),
		produces: entry.produces.map(convertPort),
		settings: entry.settings.map(convertSettingField),
		available: entry.available,
		unavailableReason: entry.unavailableReason,
		version: entry.version,
		tags: entry.tags
	};
}

function convertPort(port: ApiPort): Port {
	return {
		name: port.name,
		label: port.label,
		carries: port.carries,
		required: port.required,
		multiple: port.multiple,
		description: port.description
	};
}

function convertSettingField(field: ApiCatalogEntry['settings'][number]): SettingField {
	return {
		name: field.name,
		label: field.label,
		kind: fromApiSettingKind(field.kind),
		required: field.required,
		help: field.help,
		choices: field.choices,
		defaultValue: fromApiValue(field.defaultValue),
		sensitive: field.sensitive,
		applyMode: fromApiApplyMode(field.applyMode)
	};
}

/** Configuration defaults only ever declare text, a number, a bool, or a
 *  list of strings (see `valle_core::components::validate_configuration_value`
 *  on the signing side) — anything else, including absence, means "no
 *  declared default," never a fabricated 0/false/[]. */
function fromApiValue(value: ApiValue | undefined): SettingValue | null {
	switch (value?.kind.case) {
		case 'stringValue':
			return value.kind.value;
		case 'numberValue':
			return value.kind.value;
		case 'boolValue':
			return value.kind.value;
		case 'listValue':
			return value.kind.value.values
				.map((item) => (item.kind.case === 'stringValue' ? item.kind.value : null))
				.filter((item): item is string => item !== null);
		default:
			return null;
	}
}

function fromApiApplyMode(mode: ApiSettingApplyMode): SettingApplyMode {
	switch (mode) {
		case ApiSettingApplyMode.STARTUP:
			return 'startup';
		case ApiSettingApplyMode.DEPLOYMENT:
			return 'deployment';
		default:
			return 'invocation';
	}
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

function fromStruct(struct: JsonObject | undefined) {
	const values: Record<string, SettingValue> = {};
	for (const [key, value] of Object.entries(struct ?? {})) {
		if (typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
			values[key] = value;
		} else if (Array.isArray(value) && value.every((item) => typeof item === 'string')) {
			values[key] = value as string[];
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
function localPlan(
	composition: Composition,
	catalog: CatalogEntry[],
	catalogReady: boolean
): CompositionPlan {
	const diagnostics = localDiagnostics(composition, catalog, catalogReady);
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
