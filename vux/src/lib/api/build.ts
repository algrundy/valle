import { createClient } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { env } from '$env/dynamic/public';
import {
	BuildNodeKind as ApiBuildNodeKind,
	BuildService,
	type SystemGraph as ApiSystemGraph,
	type WorldSummary as ApiWorldSummary
} from './gen/valle/v1/vapi_pb';
import type { BuildDiagnostic, BuildNode, SystemGraph, WorldSummary } from '$lib/build/contracts';
import { systemGraphFixtures, worldSummaryFixtures } from '$lib/build/fixtures';

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const buildClient = createClient(BuildService, transport);

export type WorldsResult = { worlds: WorldSummary[]; live: boolean };
export type GraphResult = { graph: SystemGraph; live: boolean };
export type ValidationResult = {
	valid: boolean;
	diagnostics: BuildDiagnostic[];
	manifestDigest: string;
	live: boolean;
};

/** Every world VAPI currently knows how to compile. Falls back to the local
 *  fixture list — identical in shape, just not freshly compiled — when
 *  vapi is unreachable. */
export async function loadWorlds(): Promise<WorldsResult> {
	try {
		const response = await buildClient.listWorlds({ spaceId: '' });
		return { worlds: response.worlds.map(convertWorldSummary), live: true };
	} catch (error) {
		console.warn('vapi unavailable; showing local world fixtures', error);
		return { worlds: worldSummaryFixtures, live: false };
	}
}

/** The builder canvas for one world, always derived from actually
 *  compiling its Valang source server-side — never mock graph data. */
export async function loadSystemGraph(worldId: string): Promise<GraphResult> {
	try {
		const graph = await buildClient.getSystemGraph({ worldId });
		return { graph: convertSystemGraph(graph), live: true };
	} catch (error) {
		console.warn(`vapi unavailable; showing the local graph fixture for "${worldId}"`, error);
		const graph = systemGraphFixtures[worldId];
		if (!graph) throw error;
		return { graph, live: false };
	}
}

export async function validateSystem(worldId: string): Promise<ValidationResult> {
	try {
		const response = await buildClient.validateSystem({ worldId });
		return {
			valid: response.valid,
			diagnostics: response.diagnostics.map(convertDiagnostic),
			manifestDigest: response.manifestDigest,
			live: true
		};
	} catch (error) {
		console.warn(`vapi unavailable; cannot validate "${worldId}" live`, error);
		const graph = systemGraphFixtures[worldId];
		return {
			valid: graph?.valid ?? false,
			diagnostics: graph?.diagnostics ?? [
				{ code: 'offline', message: 'vapi is unreachable — showing local fixture data only.', field: '' }
			],
			manifestDigest: '',
			live: false
		};
	}
}

function convertWorldSummary(world: ApiWorldSummary): WorldSummary {
	return {
		id: world.id,
		label: world.label,
		valid: world.valid,
		systemCount: world.systemCount,
		blueprintCount: world.blueprintCount
	};
}

function convertSystemGraph(graph: ApiSystemGraph): SystemGraph {
	return {
		worldId: graph.worldId,
		worldLabel: graph.worldLabel,
		valid: graph.valid,
		blueprintCount: graph.blueprintCount,
		parallelPathCount: graph.parallelPathCount,
		diagnostics: graph.diagnostics.map(convertDiagnostic),
		nodes: graph.nodes.map((node) => ({
			id: node.id,
			label: node.label,
			kind: nodeKind(node.kind),
			role: node.role,
			detail: node.detail
		})),
		edges: graph.edges.map((edge) => ({ sourceId: edge.sourceId, targetId: edge.targetId }))
	};
}

function convertDiagnostic(diagnostic: {
	code: string;
	message: string;
	field: string;
}): BuildDiagnostic {
	return { code: diagnostic.code, message: diagnostic.message, field: diagnostic.field };
}

function nodeKind(kind: ApiBuildNodeKind): BuildNode['kind'] {
	return kind === ApiBuildNodeKind.BLUEPRINT ? 'blueprint' : 'system';
}
