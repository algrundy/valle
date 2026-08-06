import { createClient } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { env } from '$env/dynamic/public';
import {
	DocumentBlockKind,
	HighlightTone,
	QueryService,
	TableColumnKind,
	ViewKind as ApiViewKind,
	type ViewEnvelope as ApiViewEnvelope
} from './gen/virgil/v1/vapi_pb';
import type {
	DocumentViewEnvelope,
	TableViewEnvelope,
	XYViewEnvelope
} from '$lib/views/contracts';

export type GraphEntity = {
	id: string;
	name: string;
	kind: 'organization' | 'person' | 'document' | 'source';
	x: number;
	y: number;
	facts: number;
	subtitle: string;
};

export type GraphLink = {
	from: string;
	to: string;
	label: string;
	evidence: number;
};

export type ApiFixtures = {
	entities: GraphEntity[];
	links: GraphLink[];
	document: DocumentViewEnvelope;
	xy: XYViewEnvelope;
	table: TableViewEnvelope;
};

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const queryClient = createClient(QueryService, transport);

export async function loadApiFixtures(): Promise<ApiFixtures> {
	const [graph, document, xy, table] = await Promise.all([
		queryClient.executeQuery({ preferredView: ApiViewKind.ENTITY_GRAPH }),
		queryClient.executeQuery({ preferredView: ApiViewKind.DOCUMENT }),
		queryClient.executeQuery({ preferredView: ApiViewKind.XY }),
		queryClient.executeQuery({ preferredView: ApiViewKind.TABLE })
	]);

	return {
		...convertGraph(graph),
		document: convertDocument(document),
		xy: convertXy(xy),
		table: convertTable(table)
	};
}

function metadata(view: ApiViewEnvelope) {
	const milliseconds = view.generatedAt ? Number(view.generatedAt.seconds) * 1000 : Date.now();
	return {
		id: view.id,
		title: view.title,
		subtitle: view.subtitle || undefined,
		generatedAt: new Date(milliseconds).toISOString(),
		queryRevision: view.queryRevision || undefined
	};
}

function convertGraph(view: ApiViewEnvelope): Pick<ApiFixtures, 'entities' | 'links'> {
	if (view.data.case !== 'entityGraph') throw new Error('vapi returned the wrong graph payload');
	const graph = view.data.value;
	return {
		entities: graph.nodes.map((node) => ({
			id: node.id,
			name: node.label,
			kind: entityKind(node.entityType),
			x: node.x * 100,
			y: node.y * 100,
			facts: 0,
			subtitle: node.subtitle
		})),
		links: graph.edges.map((edge) => ({
			from: edge.sourceId,
			to: edge.targetId,
			label: edge.relation,
			evidence: edge.evidenceIds.length
		}))
	};
}

function entityKind(kind: string): GraphEntity['kind'] {
	if (kind === 'person' || kind === 'document' || kind === 'source') return kind;
	return 'organization';
}

function convertDocument(view: ApiViewEnvelope): DocumentViewEnvelope {
	if (view.data.case !== 'document') throw new Error('vapi returned the wrong document payload');
	const document = view.data.value;
	return {
		...metadata(view),
		kind: 'document',
		data: {
			documentId: document.documentId,
			documentType: document.documentType,
			filedAt: document.filedAt,
			source: document.source,
			pageCount: document.pageCount,
			anchors: document.anchors.map((anchor) => ({
				id: anchor.id,
				documentId: anchor.documentId,
				page: anchor.page,
				startOffset: anchor.startOffset === undefined ? undefined : Number(anchor.startOffset),
				endOffset: anchor.endOffset === undefined ? undefined : Number(anchor.endOffset),
				label: anchor.label
			})),
			blocks: document.blocks.map((block) => ({
				id: block.id,
				kind: blockKind(block.kind),
				text: block.text || undefined,
				rows: block.rows.length ? block.rows.map((row) => row.cells) : undefined,
				highlights: block.highlights.length
					? block.highlights.map((highlight) => ({
							phrase: highlight.phrase,
							tone: highlightTone(highlight.tone),
							evidenceId: highlight.evidenceId
						}))
					: undefined
			}))
		}
	};
}

function blockKind(kind: DocumentBlockKind): 'heading' | 'paragraph' | 'table' {
	if (kind === DocumentBlockKind.HEADING) return 'heading';
	if (kind === DocumentBlockKind.TABLE) return 'table';
	return 'paragraph';
}

function highlightTone(tone: HighlightTone): 'fact' | 'risk' | 'claim' {
	if (tone === HighlightTone.RISK) return 'risk';
	if (tone === HighlightTone.CLAIM) return 'claim';
	return 'fact';
}

function convertXy(view: ApiViewEnvelope): XYViewEnvelope {
	if (view.data.case !== 'xy') throw new Error('vapi returned the wrong XY payload');
	return {
		...metadata(view),
		kind: 'xy',
		data: {
			xLabel: view.data.value.xLabel,
			yLabel: view.data.value.yLabel,
			series: view.data.value.series.map((series) => ({
				id: series.id,
				label: series.label,
				unit: series.unit,
				points: series.points.map((point) => ({
					x: point.x,
					y: point.y,
					evidenceId: point.evidenceId || undefined
				}))
			}))
		}
	};
}

function convertTable(view: ApiViewEnvelope): TableViewEnvelope {
	if (view.data.case !== 'table') throw new Error('vapi returned the wrong table payload');
	return {
		...metadata(view),
		kind: 'table',
		data: {
			columns: view.data.value.columns.map((column) => ({
				key: column.key,
				label: column.label,
				kind: columnKind(column.kind)
			})),
			rows: view.data.value.rows.map((row) => ({
				id: row.id,
				values: Object.fromEntries(
					Object.entries(row.values).map(([key, value]) => [key, scalarValue(value.kind)])
				),
				evidenceIds: row.evidenceIds
			}))
		}
	};
}

function columnKind(kind: TableColumnKind): 'text' | 'number' | 'date' | 'confidence' {
	if (kind === TableColumnKind.NUMBER) return 'number';
	if (kind === TableColumnKind.DATE) return 'date';
	if (kind === TableColumnKind.CONFIDENCE) return 'confidence';
	return 'text';
}

function scalarValue(kind: { case: string | undefined; value?: unknown }): string | number {
	if (kind.case === 'numberValue') return Number(kind.value);
	if (kind.case === 'boolValue') return kind.value ? 'true' : 'false';
	if (kind.case === 'stringValue') return String(kind.value);
	return '';
}

