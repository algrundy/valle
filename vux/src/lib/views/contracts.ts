export type ViewKind = 'entity_graph' | 'document' | 'xy' | 'table';

export type ViewEnvelope<TKind extends ViewKind, TData> = {
	id: string;
	kind: TKind;
	title: string;
	subtitle?: string;
	generatedAt: string;
	queryRevision?: string;
	data: TData;
};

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

export type ResultViewEnvelope = DocumentViewEnvelope | XYViewEnvelope | TableViewEnvelope;
