export type ViewKind = 'tram_graph' | 'document' | 'xy' | 'table';

export type ViewEnvelope<TKind extends ViewKind, TData> = {
	id: string;
	kind: TKind;
	title: string;
	subtitle?: string;
	generatedAt: string;
	queryRevision?: string;
	data: TData;
};

// Mirrors valle.v1.TramGraphView. A tram carries no "kind" on the wire —
// only a label, an optional subtitle, a canvas position, and whichever
// components are currently attached to it — so the UI renders every node
// the same way and lets the attached components speak for what it is.
export type TramComponentSummary = { componentId: string; label: string };

export type TramGraphNode = {
	id: string;
	label: string;
	subtitle: string;
	x: number;
	y: number;
	components: TramComponentSummary[];
};

export type TramGraphEdge = {
	id: string;
	from: string;
	to: string;
	relation: string;
	evidenceCount: number;
};

export type TramGraphViewData = {
	nodes: TramGraphNode[];
	edges: TramGraphEdge[];
};

export type TramGraphViewEnvelope = ViewEnvelope<'tram_graph', TramGraphViewData>;

export type EvidenceAnchor = {
	id: string;
	documentId: string;
	page?: number;
	startOffset?: number;
	endOffset?: number;
	label: string;
};

export type DocumentBlock = {
	id: string;
	kind: 'heading' | 'paragraph' | 'table';
	text?: string;
	rows?: string[][];
	highlights?: Array<{
		phrase: string;
		tone: 'fact' | 'risk' | 'claim';
		evidenceId: string;
	}>;
};

export type DocumentViewData = {
	documentId: string;
	documentType: string;
	filedAt: string;
	source: string;
	pageCount: number;
	blocks: DocumentBlock[];
	anchors: EvidenceAnchor[];
};

export type XYSeries = {
	id: string;
	label: string;
	unit: string;
	points: Array<{ x: string; y: number; evidenceId?: string }>;
};

export type XYViewData = {
	xLabel: string;
	yLabel: string;
	series: XYSeries[];
};

export type TableColumn = {
	key: string;
	label: string;
	kind: 'text' | 'number' | 'date' | 'confidence';
};

export type TableRow = {
	id: string;
	values: Record<string, string | number>;
	evidenceIds: string[];
};

export type TableViewData = {
	columns: TableColumn[];
	rows: TableRow[];
};

export type DocumentViewEnvelope = ViewEnvelope<'document', DocumentViewData>;
export type XYViewEnvelope = ViewEnvelope<'xy', XYViewData>;
export type TableViewEnvelope = ViewEnvelope<'table', TableViewData>;

export type ResultViewEnvelope =
	| TramGraphViewEnvelope
	| DocumentViewEnvelope
	| XYViewEnvelope
	| TableViewEnvelope;
