// Local shapes for the visual system/world builder. Mirrors valle.v1's
// BuildService messages field-for-field so the wire converter in
// `$lib/api/build.ts` is a straight rename, not a redesign.

export type WorldSummary = {
	id: string;
	label: string;
	valid: boolean;
	systemCount: number;
	blueprintCount: number;
};

export type BuildNodeKind = 'system' | 'blueprint';

export type BuildNode = {
	id: string;
	label: string;
	kind: BuildNodeKind;
	/** System: its declared role (target, extractor, fact-compiler, indexer, ...).
	 *  Blueprint: "fact" or "data". */
	role: string;
	/** System: the component it installs. Blueprint: its pinned version, if any. */
	detail: string;
};

export type BuildEdge = {
	sourceId: string;
	targetId: string;
};

export type BuildDiagnostic = {
	code: string;
	message: string;
	field: string;
};

export type SystemGraph = {
	worldId: string;
	worldLabel: string;
	valid: boolean;
	nodes: BuildNode[];
	edges: BuildEdge[];
	blueprintCount: number;
	parallelPathCount: number;
	diagnostics: BuildDiagnostic[];
};
