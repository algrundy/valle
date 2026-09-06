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
} from './gen/valle/v1/vapi_pb';
import type {
	DocumentViewEnvelope,
	TableViewEnvelope,
	TramGraphViewEnvelope,
	XYViewEnvelope
} from '$lib/views/contracts';

export type ApiFixtures = {
	tramGraph: TramGraphViewEnvelope;
	document: DocumentViewEnvelope;
	xy: XYViewEnvelope;
	table: TableViewEnvelope;
};

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const queryClient = createClient(QueryService, transport);

function unwrapView<T>(view: T | null | undefined, errorMessage: string): T {
	if (view === null || view === undefined) {
		throw new Error(errorMessage);
	}
	return view;
}

export async function loadApiFixtures(): Promise<ApiFixtures> {
	const [tramGraph, document, xy, table] = await Promise.all([
		queryClient.executeQuery({ preferredView: ApiViewKind.TRAM_GRAPH }),
		queryClient.executeQuery({ preferredView: ApiViewKind.DOCUMENT }),
		queryClient.executeQuery({ preferredView: ApiViewKind.XY }),
		queryClient.executeQuery({ preferredView: ApiViewKind.TABLE })
	]);

	return {
		tramGraph: convertTramGraph(unwrapView(tramGraph.view, 'Missing view in tramGraph response')),
		document: convertDocument(unwrapView(document.view, 'Missing view in document response')),
		xy: convertXy(unwrapView(xy.view, 'Missing view in xy response')),
		table: convertTable(unwrapView(table.view, 'Missing view in table response'))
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

function convertTramGraph(view: ApiViewEnvelope): TramGraphViewEnvelope {
	if (view.data.case !== 'tramGraph') throw new Error('vapi returned the wrong tram graph payload');
	const graph = view.data.value;
	return {
		...metadata(view),
		kind: 'tram_graph',
		data: {
			nodes: graph.nodes.map((node) => ({
				id: node.tramId,
				label: node.label,
				subtitle: node.subtitle,
				x: node.x * 100,
				y: node.y * 100,
				components: node.components.map((component) => ({
					componentId: component.componentId,
					label: component.label
				}))
			})),
			edges: graph.edges.map((edge) => ({
				id: edge.id,
				from: edge.sourceTramId,
				to: edge.targetTramId,
				relation: edge.relation,
				evidenceCount: edge.evidenceIds.length
			}))
		}
	};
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
