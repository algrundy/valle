<script lang="ts">
	import SymbolGlyph from '$lib/builder/SymbolGlyph.svelte';

	type ViewMode = 'blueprint' | 'preview';
	type NodeKind = 'subject' | 'fact' | 'derived' | 'relation' | 'entity' | 'evidence';
	type AddKind = 'property' | 'relationship' | 'derived' | 'evidence';
	type CandidateField = {
		id: string; documentId: string; group: string; header: string; label: string;
		type: string; value: string; confidence: number; semantic: string;
	};
	type SourceDocument = {
		id: string; name: string; shortName: string; type: string; source: string;
		records: string; reliability: number; accent: 'blue' | 'orange' | 'coral';
	};
	type FactNode = {
		id: string; kind: NodeKind; title: string; binding: string; value: string;
		x: number; y: number; fieldRef?: string; rule: string; source: string;
		confidence?: number; added?: boolean;
	};
	type FactEdge = {
		id: string; from: string; to: string; label: string;
		kind?: 'support' | 'relation' | 'evidence';
	};

	const documents: SourceDocument[] = [
		{ id: 'epss', name: 'EPSS daily scores', shortName: 'EPSS', type: 'Compressed CSV', source: 'FIRST.org', records: '318k rows', reliability: 96, accent: 'blue' },
		{ id: 'kev', name: 'Known Exploited Vulnerabilities', shortName: 'CISA KEV', type: 'CSV catalog', source: 'CISA', records: '1.4k rows', reliability: 99, accent: 'orange' },
		{ id: 'attack', name: 'Enterprise ATT&CK', shortName: 'ATT&CK', type: 'STIX 2.1 JSON', source: 'MITRE', records: '18k objects', reliability: 98, accent: 'coral' },
		{ id: 'urlhaus', name: 'URLhaus recent URLs', shortName: 'URLhaus', type: 'CSV feed', source: 'abuse.ch', records: '92k rows', reliability: 91, accent: 'coral' }
	];
	const fields: CandidateField[] = [
		{ id: 'cve', documentId: 'epss', group: 'EPSS', header: 'cve', label: 'CVE identity', type: 'identity', value: 'CVE-2026-12345', confidence: 99, semantic: 'vulnerability identifier' },
		{ id: 'epss', documentId: 'epss', group: 'EPSS', header: 'epss', label: 'EPSS probability', type: 'decimal', value: '0.978', confidence: 98, semantic: 'exploitation probability' },
		{ id: 'percentile', documentId: 'epss', group: 'EPSS', header: 'percentile', label: 'EPSS percentile', type: 'decimal', value: '0.994', confidence: 96, semantic: 'probability percentile' },
		{ id: 'kev-cve', documentId: 'kev', group: 'CISA KEV', header: 'cveID', label: 'CVE identity', type: 'identity', value: 'CVE-2026-12345', confidence: 99, semantic: 'vulnerability identifier' },
		{ id: 'known', documentId: 'kev', group: 'CISA KEV', header: 'knownRansomwareCampaignUse', label: 'Known exploited', type: 'boolean', value: 'true', confidence: 94, semantic: 'exploitation observation' },
		{ id: 'vendor', documentId: 'kev', group: 'CISA KEV', header: 'vendorProject', label: 'Vendor', type: 'entity', value: 'Fortinet', confidence: 91, semantic: 'organization identity' },
		{ id: 'product', documentId: 'kev', group: 'CISA KEV', header: 'product', label: 'Affected product', type: 'entity', value: 'FortiOS', confidence: 92, semantic: 'software identity' },
		{ id: 'due', documentId: 'kev', group: 'CISA KEV', header: 'dueDate', label: 'Remediation due', type: 'date', value: '2026-09-30', confidence: 97, semantic: 'effective date' }
	];

	const initialNodes: FactNode[] = [
		{ id: 'vulnerability', kind: 'subject', title: 'Vulnerability', binding: 'candidate.cve_id', value: 'CVE-2026-12345', x: 47, y: 47, fieldRef: 'cve', rule: 'Use the normalized CVE identifier as the stable subject identity.', source: 'EPSS · cve', confidence: 99 },
		{ id: 'probability', kind: 'fact', title: 'Exploitation probability', binding: 'decimal(candidate.epss)', value: '97.8%', x: 21, y: 22, fieldRef: 'epss', rule: 'Record the current EPSS probability for this vulnerability.', source: 'EPSS · epss', confidence: 98 },
		{ id: 'percentile-fact', kind: 'fact', title: 'EPSS percentile', binding: 'decimal(candidate.percentile)', value: '99.4th', x: 19, y: 69, fieldRef: 'percentile', rule: 'Record the vulnerability position within the scored CVE population.', source: 'EPSS · percentile', confidence: 96 },
		{ id: 'exploited', kind: 'fact', title: 'Known exploited', binding: 'candidate.known_exploited', value: 'True', x: 72, y: 20, fieldRef: 'known', rule: 'Establish an exploitation observation when the candidate is present in KEV.', source: 'CISA KEV · knownRansomwareCampaignUse', confidence: 94 },
		{ id: 'affects', kind: 'relation', title: 'Affects product', binding: 'subject → candidate.product', value: 'FortiOS', x: 74, y: 51, fieldRef: 'product', rule: 'Connect the vulnerability subject to the normalized software identity.', source: 'CISA KEV · product', confidence: 92 },
		{ id: 'fortios', kind: 'entity', title: 'Software', binding: 'candidate.product', value: 'FortiOS', x: 91, y: 51, fieldRef: 'product', rule: 'Resolve or create the software entity identified by the product field.', source: 'CISA KEV · product', confidence: 92 },
		{ id: 'priority', kind: 'derived', title: 'Immediate remediation', binding: 'epss > .8 AND known_exploited', value: 'Required', x: 51, y: 83, rule: 'Establish when exploitation probability exceeds 0.8 and KEV evidence exists.', source: 'Derived from two facts', confidence: 97 }
	];
	const initialEdges: FactEdge[] = [
		{ id: 'subject-probability', from: 'vulnerability', to: 'probability', label: 'has exploitation probability' },
		{ id: 'subject-percentile', from: 'vulnerability', to: 'percentile-fact', label: 'has EPSS percentile' },
		{ id: 'subject-exploited', from: 'vulnerability', to: 'exploited', label: 'is known exploited' },
		{ id: 'subject-affects', from: 'vulnerability', to: 'affects', label: 'affects', kind: 'relation' },
		{ id: 'affects-software', from: 'affects', to: 'fortios', label: 'object', kind: 'relation' },
		{ id: 'subject-priority', from: 'vulnerability', to: 'priority', label: 'requires immediate remediation' },
		{ id: 'probability-priority', from: 'probability', to: 'priority', label: 'supports', kind: 'support' },
		{ id: 'exploited-priority', from: 'exploited', to: 'priority', label: 'supports', kind: 'support' }
	];

	let viewMode = $state<ViewMode>('blueprint');
	let nodes = $state(initialNodes.map((node) => ({ ...node })));
	let edges = $state(initialEdges.map((edge) => ({ ...edge })));
	let selectedId = $state('vulnerability');
	let radialOpen = $state(false);
	let armedKind = $state<AddKind | null>(null);
	let attachFromId = $state('vulnerability');
	let draggedField = $state<CandidateField | null>(null);
	let fieldQuery = $state('');
	let selectedDocuments = $state(['epss', 'kev']);
	let documentMenuOpen = $state(false);
	let mapHome = $state('investigation-glacier');
	let inspectorTab = $state<'rule' | 'evidence'>('rule');
	let canvas = $state<HTMLDivElement | null>(null);
	let dragSession = $state<{ id: string; pointerId: number } | null>(null);
	let zoom = $state(.9);
	let editingEdgeId = $state<string | null>(null);
	let showTechnicalBinding = $state(false);
	let toast = $state('Synthetic preview · nothing on this page is saved');
	const predicateSchema = [
		'has exploitation probability', 'has EPSS percentile', 'is known exploited',
		'affects', 'object', 'relates to', 'requires immediate remediation', 'reported by', 'observed on', 'supported by', 'supports'
	];

	let selected = $derived(nodes.find((node) => node.id === selectedId) ?? nodes[0]);
	let selectedField = $derived(fields.find((field) => field.id === selected?.fieldRef));
	let selectedDocument = $derived(documents.find((document) => document.id === selectedField?.documentId));
	let selectedEdge = $derived(edges.find((edge) => edge.to === selectedId && edge.kind !== 'support' && edge.kind !== 'evidence'));
	let visibleFields = $derived(fields.filter((field) => {
		const query = fieldQuery.trim().toLowerCase();
		return selectedDocuments.includes(field.documentId) && (!query || `${field.header} ${field.label} ${field.semantic}`.toLowerCase().includes(query));
	}));
	let mappedFields = $derived(new Set(nodes.flatMap((node) => node.fieldRef ? [node.fieldRef] : [])));
	let selectedHomeLabel = $derived(mapHome.startsWith('investigation') ? 'investigation' : mapHome.startsWith('organization') ? 'organization' : 'personal drafts');

	function nodeById(id: string) { return nodes.find((node) => node.id === id); }
	function wirePath(edge: FactEdge) {
		const from = nodeById(edge.from); const to = nodeById(edge.to);
		if (!from || !to) return '';
		const bend = Math.max(5, Math.abs(to.x - from.x) * .42);
		const direction = to.x >= from.x ? 1 : -1;
		return `M ${from.x} ${from.y} C ${from.x + bend * direction} ${from.y}, ${to.x - bend * direction} ${to.y}, ${to.x} ${to.y}`;
	}
	function edgeMidpoint(edge: FactEdge, index = 0) {
		const from = nodeById(edge.from); const to = nodeById(edge.to);
		if (!from || !to) return { x: 0, y: 0 };
		const dx = to.x - from.x; const dy = to.y - from.y;
		const length = Math.max(1, Math.hypot(dx, dy));
		const lane = ((index % 5) - 2) * 2.5;
		const position = edge.from === 'vulnerability' ? .56 : .48;
		return { x: from.x + dx * position + (-dy / length) * lane, y: from.y + dy * position + (dx / length) * lane };
	}
	function arm(kind: AddKind) {
		armedKind = kind; attachFromId = selectedId; radialOpen = false;
		toast = `${kind[0].toUpperCase()}${kind.slice(1)} will attach to ${selected?.title ?? 'the highlighted node'}`;
	}
	function beginFieldDrag(event: DragEvent, field: CandidateField) {
		draggedField = field;
		event.dataTransfer?.setData('text/x-vux-field', field.id);
		if (event.dataTransfer) event.dataTransfer.effectAllowed = 'copy';
	}
	function addFieldAt(field: CandidateField, x: number, y: number) {
		const kind: NodeKind = armedKind === 'derived' ? 'derived' : armedKind === 'evidence' ? 'evidence' : armedKind === 'relationship' || field.type === 'entity' ? 'relation' : 'fact';
		const id = `draft-${field.id}-${nodes.length}`;
		const wrapper = field.type === 'decimal' ? ['decimal(', ')'] : ['', ''];
		nodes = [...nodes, {
			id, kind, title: field.label, binding: `${wrapper[0]}candidate.${field.header}${wrapper[1]}`,
			value: field.value, x, y, fieldRef: field.id,
			rule: `Use ${field.label.toLowerCase()} from the inferred ${field.group} candidate.`,
			source: `${field.group} · ${field.header}`, confidence: field.confidence, added: true
		}];
		edges = [...edges, {
			id: `edge-${id}`, from: attachFromId || selectedId, to: id,
			label: kind === 'derived' ? 'supports' : kind === 'relation' ? 'relates to' : kind === 'evidence' ? 'supported by' : `has ${field.semantic}`,
			kind: kind === 'derived' ? 'support' : kind === 'relation' ? 'relation' : kind === 'evidence' ? 'evidence' : undefined
		}];
		selectedId = id; armedKind = null; settleNode(id); toast = `${field.label} attached to the highlighted node`;
	}
	function dropField(event: DragEvent) {
		event.preventDefault();
		const id = event.dataTransfer?.getData('text/x-vux-field');
		const field = fields.find((item) => item.id === id) ?? draggedField;
		const rect = canvas?.getBoundingClientRect();
		if (!field || !rect) return;
		const rawX = ((event.clientX - rect.left) / rect.width) * 100;
		const rawY = ((event.clientY - rect.top) / rect.height) * 100;
		addFieldAt(field,
			Math.min(93, Math.max(7, 50 + (rawX - 50) / zoom)),
			Math.min(90, Math.max(10, 50 + (rawY - 50) / zoom)));
		draggedField = null;
	}
	function startNodeDrag(event: PointerEvent, id: string) {
		if (event.button !== 0) return;
		(event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
		dragSession = { id, pointerId: event.pointerId }; selectedId = id;
	}
	function moveNode(event: PointerEvent) {
		if (!dragSession || dragSession.pointerId !== event.pointerId || !canvas) return;
		const rect = canvas.getBoundingClientRect();
		const rawX = ((event.clientX - rect.left) / rect.width) * 100;
		const rawY = ((event.clientY - rect.top) / rect.height) * 100;
		const x = Math.min(94, Math.max(6, 50 + (rawX - 50) / zoom));
		const y = Math.min(91, Math.max(9, 50 + (rawY - 50) / zoom));
		nodes = nodes.map((node) => node.id === dragSession?.id ? { ...node, x, y } : node);
	}
	function resetMap() {
		nodes = initialNodes.map((node) => ({ ...node })); edges = initialEdges.map((edge) => ({ ...edge }));
		selectedId = 'vulnerability'; radialOpen = false; armedKind = null; zoom = .9; toast = 'Layout and view reset';
	}
	function removeSelected() {
		if (!selected?.added) return;
		nodes = nodes.filter((node) => node.id !== selectedId);
		edges = edges.filter((edge) => edge.from !== selectedId && edge.to !== selectedId);
		selectedId = 'vulnerability'; toast = 'Synthetic fact removed';
	}
	function toggleDocument(id: string) {
		selectedDocuments = selectedDocuments.includes(id)
			? selectedDocuments.filter((item) => item !== id)
			: [...selectedDocuments, id];
	}
	function updateSelected(patch: Partial<FactNode>) {
		nodes = nodes.map((node) => node.id === selectedId ? { ...node, ...patch } : node);
	}
	function updateEdgeLabel(id: string, label: string) {
		edges = edges.map((edge) => edge.id === id ? { ...edge, label } : edge);
	}
	function predicateAssessment(predicate: string | undefined) {
		if (!predicate) return { tone: 'muted', text: 'Subjects do not require a predicate.' };
		const normalized = predicate.trim().toLowerCase();
		const exact = predicateSchema.find((item) => item.toLowerCase() === normalized);
		if (exact) return { tone: 'good', text: 'Existing predicate · exact schema match' };
		const words = new Set(normalized.split(/\s+/));
		const similar = predicateSchema.map((item) => ({ item, score: item.split(/\s+/).filter((word) => words.has(word)).length })).sort((a, b) => b.score - a.score)[0];
		return similar?.score > 0 ? { tone: 'warn', text: `Similar predicate exists: “${similar.item}”` } : { tone: 'warn', text: 'New predicate · it will be added to this map’s schema' };
	}
	function rotateMap(degrees: number) {
		const pivot = nodeById('vulnerability') ?? { x: 50, y: 50 };
		const angle = degrees * Math.PI / 180;
		nodes = nodes.map((node) => {
			if (node.id === 'vulnerability') return node;
			const dx = node.x - pivot.x; const dy = node.y - pivot.y;
			return { ...node, x: Math.min(94, Math.max(6, pivot.x + dx * Math.cos(angle) - dy * Math.sin(angle))), y: Math.min(91, Math.max(9, pivot.y + dx * Math.sin(angle) + dy * Math.cos(angle))) };
		});
		toast = `Map rotated ${degrees > 0 ? 'clockwise' : 'counterclockwise'}`;
	}
	function changeZoom(delta: number) {
		zoom = Math.min(1.25, Math.max(.65, Math.round((zoom + delta) * 100) / 100));
	}
	function settleNode(id: string) {
		const moving = nodeById(id); const rect = canvas?.getBoundingClientRect();
		if (!moving || !rect) return;
		let x = moving.x; let y = moving.y;
		for (const other of nodes) {
			if (other.id === id) continue;
			const dx = ((x - other.x) / 100) * rect.width;
			const dy = ((y - other.y) / 100) * rect.height;
			if (Math.abs(dx) < 145 && Math.abs(dy) < 72) {
				const push = dy >= 0 ? 82 : -82;
				y = Math.min(90, Math.max(10, other.y + (push / rect.height) * 100));
			}
		}
		nodes = nodes.map((node) => node.id === id ? { ...node, x, y } : node);
	}
	function finishNodeDrag() {
		if (dragSession) settleNode(dragSession.id);
		dragSession = null;
	}
	function moveSelection(key: 'arrowup' | 'arrowdown' | 'arrowleft' | 'arrowright') {
		const current = nodeById(selectedId); if (!current) return;
		const direction = key === 'arrowup' ? { x: 0, y: -1 } : key === 'arrowdown' ? { x: 0, y: 1 } : key === 'arrowleft' ? { x: -1, y: 0 } : { x: 1, y: 0 };
		const candidates = nodes.flatMap((node) => {
			if (node.id === current.id) return [];
			const dx = node.x - current.x; const dy = node.y - current.y;
			const forward = dx * direction.x + dy * direction.y;
			if (forward <= 0) return [];
			const sideways = Math.abs(dx * direction.y - dy * direction.x);
			return [{ id: node.id, score: forward + sideways * 2.5 }];
		}).sort((a, b) => a.score - b.score);
		if (!candidates[0]) return;
		selectedId = candidates[0].id; radialOpen = false;
		queueMicrotask(() => document.querySelector<HTMLElement>(`[data-fact-node="${selectedId}"]`)?.focus());
	}
	function handleKeydown(event: KeyboardEvent) {
		const target = event.target as HTMLElement | null;
		if (target && ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName)) return;
		if (event.metaKey || event.ctrlKey || event.altKey) return;
		const key = event.key.toLowerCase();
		if (['arrowup', 'arrowdown', 'arrowleft', 'arrowright'].includes(key)) { event.preventDefault(); moveSelection(key as 'arrowup' | 'arrowdown' | 'arrowleft' | 'arrowright'); }
		else if (key === 'p') arm('property'); else if (key === 'r') arm('relationship');
		else if (key === 'd') arm('derived'); else if (key === 'e') arm('evidence');
		else if (key === 'escape') { armedKind = null; radialOpen = false; toast = 'Action cancelled'; }
	}
	function focusEditor(element: HTMLInputElement) {
		queueMicrotask(() => { element.focus(); element.select(); });
	}
</script>

<svelte:window onkeydown={handleKeydown} />
<svelte:head><title>Fact Map · vux</title></svelte:head>

<div class="fact-workbench">
	<header class="fact-header">
		<div class="heading-copy">
			<p>Fact map</p>
			<div><h1>Vulnerability priority</h1><span>Draft</span>
				<label class="home-picker">Home
					<select bind:value={mapHome} aria-label="Fact map home">
						<option value="investigation-glacier">Investigation · Operation Glacier</option>
						<option value="organization-dozer">Organization · Dozer</option>
						<option value="personal-drafts">Personal drafts</option>
					</select>
				</label>
			</div>
		</div>
		<div class="header-actions">
			<div class="mode-switch" aria-label="Canvas display">
				<button class:active={viewMode === 'blueprint'} type="button" onclick={() => (viewMode = 'blueprint')}>Blueprint</button>
				<button class:active={viewMode === 'preview'} type="button" onclick={() => (viewMode = 'preview')}>Sample preview</button>
			</div>
			<button class="quiet-button" type="button" onclick={() => (toast = `Fact map saved to ${selectedHomeLabel}`)}>Save map</button>
			<button class="primary-button" type="button" onclick={() => { viewMode = 'preview'; toast = 'Previewing 24 synthetic candidate groups'; }}>Preview 24 candidates</button>
		</div>
	</header>

	<div class="workbench-grid">
		<aside class="field-rail">
			<div class="rail-heading"><div><p>Candidate vocabulary</p><h2>Inferred fields</h2></div><span>8</span></div>
			<p class="rail-copy">Drag a field onto the map. Vux has already inferred its type and likely meaning.</p>
			<label class="field-search"><span>⌕</span><input bind:value={fieldQuery} aria-label="Search candidate fields" placeholder="Find a header…" /></label>
			<div class="document-selector">
				<button class="document-trigger" type="button" aria-expanded={documentMenuOpen} onclick={() => (documentMenuOpen = !documentMenuOpen)}>
					<span class="document-stack"><i>E</i><i>K</i></span>
					<span><small>Available document set</small><b>{selectedDocuments.length} documents selected</b></span>
					<em>{documentMenuOpen ? '⌃' : '⌄'}</em>
				</button>
				{#if documentMenuOpen}
					<div class="document-menu">
						<header><div><b>Select evidence sources</b><small>Fields update with the active document set.</small></div><button type="button" aria-label="Close document selector" onclick={() => (documentMenuOpen = false)}>×</button></header>
						{#each documents as document (document.id)}
							<label class="document-option">
								<input type="checkbox" checked={selectedDocuments.includes(document.id)} onchange={() => toggleDocument(document.id)} />
								<span class:orange={document.accent === 'orange'} class:coral={document.accent === 'coral'}>{document.shortName[0]}</span>
								<div><b>{document.name}</b><small>{document.type} · {document.source} · {document.records}</small></div>
								<em>{document.reliability}%</em>
							</label>
						{/each}
					</div>
				{/if}
			</div>
			<div class="field-list">
				{#each visibleFields as field (field.id)}
					<button class="field-card" class:mapped={mappedFields.has(field.id)} type="button" draggable="true"
					ondragstart={(event) => beginFieldDrag(event, field)} ondragend={() => (draggedField = null)}
						ondblclick={() => addFieldAt(field, 34 + Math.random() * 34, 28 + Math.random() * 42)}
						onclick={() => (toast = `${field.header} · inferred as ${field.semantic}`)}>
						<span class="grab">⠿</span><span class="field-copy"><b>{field.label}</b><small>{field.group} · <code>{field.header}</code></small></span>
						<span class="field-type">{field.type}</span>{#if mappedFields.has(field.id)}<i aria-label="Mapped">●</i>{/if}
					</button>
				{/each}
			</div>
			<div class="inference-note"><span>✦</span><div><b>6 of 8 fields confidently mapped</b><p>Inference becomes explicit Valang when this map is saved.</p></div></div>
		</aside>

		<main class="map-stage">
			<div class="map-toolbar">
				<div class="map-identity"><span></span><b>Map workspace</b><small>Vulnerability priority · {nodes.length} rules · {selectedDocuments.length} sources</small></div>
				<div class="map-tools">
					<button type="button" title="Rotate counterclockwise" aria-label="Rotate counterclockwise" onclick={() => rotateMap(-15)}>↶</button>
					<button type="button" title="Rotate clockwise" aria-label="Rotate clockwise" onclick={() => rotateMap(15)}>↷</button>
					<button type="button" onclick={resetMap}>Reset</button>
					<button type="button" aria-label="Zoom out" onclick={() => changeZoom(-.1)}>−</button><span>{Math.round(zoom * 100)}%</span><button type="button" aria-label="Zoom in" onclick={() => changeZoom(.1)}>＋</button>
				</div>
			</div>
			<div class="fact-canvas" class:drop-ready={draggedField !== null} bind:this={canvas} role="application" aria-label="Synthetic vulnerability fact map"
				ondragover={(event) => { event.preventDefault(); if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy'; }} ondrop={dropField}
				onpointermove={moveNode} onpointerup={finishNodeDrag} onpointercancel={finishNodeDrag}>
				<div class="canvas-context"><span class="live-dot"></span>{viewMode === 'blueprint' ? 'Blueprint rules' : 'CVE-2026-12345 preview'}</div>
				<div class="canvas-guide">Arrow keys select · P/R/D/E attach to the highlighted node</div>
				<div class="graph-layer" style={`transform:scale(${zoom})`}>
					<svg class="fact-wires" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
						<defs><filter id="wire-glow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation=".5" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
						{#each edges as edge (edge.id)}
							<path class="wire-underlay" d={wirePath(edge)} vector-effect="non-scaling-stroke" />
							<path class="fact-wire" class:support={edge.kind === 'support'} class:relation={edge.kind === 'relation'} d={wirePath(edge)} vector-effect="non-scaling-stroke" />
						{/each}
					</svg>
					{#each edges as edge, index (edge.id)}
						{@const midpoint = edgeMidpoint(edge, index)}
						<div class="edge-label" class:editing={editingEdgeId === edge.id} style={`left:${midpoint.x}%;top:${midpoint.y}%`}>
							{#if editingEdgeId === edge.id}
								<input aria-label="Predicate" list="predicate-schema" value={edge.label} use:focusEditor
									oninput={(event) => updateEdgeLabel(edge.id, event.currentTarget.value)}
									onblur={() => (editingEdgeId = null)}
									onkeydown={(event) => { if (event.key === 'Enter' || event.key === 'Escape') (event.currentTarget as HTMLInputElement).blur(); }} />
							{:else}
								<button type="button" title={`${edge.label} · click to edit`} onclick={() => { selectedId = edge.to; editingEdgeId = edge.id; }}>{edge.label}<span>✎</span></button>
							{/if}
						</div>
					{/each}
					{#each nodes as node (node.id)}
						<button class="map-node" class:subject={node.kind === 'subject'} class:derived={node.kind === 'derived'} class:relation-node={node.kind === 'relation'} class:entity-node={node.kind === 'entity'} class:evidence-node={node.kind === 'evidence'} class:selected={selectedId === node.id}
							data-fact-node={node.id} tabindex={selectedId === node.id ? 0 : -1} type="button" style={`left:${node.x}%; top:${node.y}%`} onpointerdown={(event) => startNodeDrag(event, node.id)}
							onclick={(event) => { event.stopPropagation(); selectedId = node.id; if (node.kind === 'subject') radialOpen = !radialOpen; }}>
							<span class="node-icon">{#if node.kind === 'subject'}◇{:else if node.kind === 'derived'}✦{:else if node.kind === 'relation'}↗{:else if node.kind === 'entity'}⬡{:else if node.kind === 'evidence'}⌕{:else}<SymbolGlyph kind="fact" size={19} />{/if}</span>
							<span class="node-copy"><small>{node.kind === 'subject' ? 'Central subject' : node.kind === 'derived' ? 'Derived fact' : node.kind === 'relation' ? 'Relationship fact' : node.kind === 'entity' ? 'Entity' : node.kind === 'evidence' ? 'Evidence' : 'Property fact'}</small><b>{node.title}</b><em>{viewMode === 'preview' ? node.value : node.binding}</em></span>
							{#if node.confidence}<span class="confidence">{node.confidence}%</span>{/if}
						</button>
					{/each}
					{#if radialOpen}
						<div class="radial-menu" style={`left:${nodeById('vulnerability')?.x ?? 47}%; top:${nodeById('vulnerability')?.y ?? 47}%`}>
							<button class="radial-property" type="button" onclick={() => arm('property')}><span>P</span>Property</button>
							<button class="radial-relation" type="button" onclick={() => arm('relationship')}><span>R</span>Relation</button>
							<button class="radial-derived" type="button" onclick={() => arm('derived')}><span>D</span>Derived</button>
							<button class="radial-evidence" type="button" onclick={() => arm('evidence')}><span>E</span>Evidence</button>
						</div>
					{/if}
				</div>
				<datalist id="predicate-schema">{#each predicateSchema as predicate}<option value={predicate}></option>{/each}</datalist>
				{#if draggedField || armedKind}<div class="drop-message"><button class="drop-close" type="button" aria-label="Cancel create fact" onclick={() => { draggedField = null; armedKind = null; }}>×</button><span>＋</span><b>{draggedField ? `Drop ${draggedField.label}` : `Drag a field to create a ${armedKind}`}</b><small>It will attach to {nodeById(attachFromId)?.title ?? 'the highlighted node'}.</small></div>{/if}
				<div class="key-legend"><kbd>↑↓←→</kbd> select <kbd>P</kbd> property <kbd>R</kbd> relationship <kbd>D</kbd> derived <kbd>E</kbd> evidence</div>
			</div>
			<footer class="map-status"><span class="status-ready">● Ready to preview</span><span>{nodes.length} fact rules</span><span>{selectedDocuments.length} source documents</span><span>{nodes.filter((node) => node.kind === 'derived').length} derived fact</span><p>{toast}</p></footer>
		</main>

		<aside class="fact-inspector">
			<div class="inspector-heading"><div><p>Selected {selected?.kind ?? 'node'}</p><h2>{selected?.title}</h2></div><button type="button" aria-label="More options">•••</button></div>
			<p class="inspector-subtitle">{selected?.source}</p>
			<section class="provenance-spotlight">
				<div class="provenance-main">
					<span>{selectedDocument?.shortName[0] ?? '✦'}</span>
					<div><small>PROVENANCE</small><b>{selectedDocument?.name ?? 'Combined evidence'}</b><p>{selectedDocument ? `${selectedDocument.type} · ${selectedDocument.source}` : 'Derived from EPSS + CISA KEV'}</p></div>
					<strong>{selectedDocument?.reliability ?? 97}<small>/100</small></strong>
				</div>
				<i><span style={`width:${selectedDocument?.reliability ?? 97}%`}></span></i>
			</section>
			<div class="inspector-tabs"><button class:active={inspectorTab === 'rule'} type="button" onclick={() => (inspectorTab = 'rule')}>Rule</button><button class:active={inspectorTab === 'evidence'} type="button" onclick={() => (inspectorTab = 'evidence')}>Evidence</button></div>
			{#if inspectorTab === 'rule'}
				<section class="inspector-section">
					<label>Fact kind<select><option>{selected?.kind === 'subject' ? 'Subject identity' : selected?.kind === 'derived' ? 'Derived fact' : selected?.kind === 'relation' ? 'Relationship' : selected?.kind === 'entity' ? 'Entity identity' : 'Property'}</option></select></label>
					<label>Display label<input value={selected?.title ?? ''} oninput={(event) => updateSelected({ title: event.currentTarget.value })} /><small class="field-help">How this node appears on the map. It does not change the relationship schema.</small></label>
					{#if selectedEdge}
						<label>Predicate<input list="predicate-schema" value={selectedEdge.label} oninput={(event) => updateEdgeLabel(selectedEdge.id, event.currentTarget.value)} /><small class="field-help">The reusable, validated relationship between the connected facts.</small></label>
						<div class="predicate-status" class:good={predicateAssessment(selectedEdge.label).tone === 'good'} class:warn={predicateAssessment(selectedEdge.label).tone === 'warn'}><span>●</span>{predicateAssessment(selectedEdge.label).text}</div>
					{/if}
					<label>Value comes from
						<div class="binding-path"><span>{selectedDocument?.shortName ?? (selected?.kind === 'derived' ? 'Facts' : 'Subject')}</span><b>→</b><span>{selectedField?.header ?? (selected?.kind === 'derived' ? 'supporting facts' : 'identity')}</span><b>→</b><span>{selected?.kind === 'derived' ? 'rule' : selected?.kind}</span></div>
						<button class="technical-toggle" type="button" onclick={() => (showTechnicalBinding = !showTechnicalBinding)}>{showTechnicalBinding ? 'Hide' : 'Show'} technical binding</button>
						{#if showTechnicalBinding}<div class="code-field"><code>{selected?.binding}</code><button type="button" title="Copy binding" onclick={() => (toast = 'Binding copied in synthetic mode')}>⌘</button></div>{/if}
					</label>
				</section>
				<section class="rule-card"><div><span>✦</span><b>Plain-language rule</b></div><p>{selected?.rule}</p><button type="button" onclick={() => (toast = 'Rule editor opened in synthetic mode')}>Edit operations</button></section>
				<section class="inspector-section compact">
					<div class="section-title"><b>Behavior</b><button type="button">Advanced</button></div>
					<label class="switch-row"><span><b>Require evidence</b><small>Do not establish without a source.</small></span><input type="checkbox" checked /></label>
					<label class="switch-row"><span><b>Track changes</b><small>Supersede when the value changes.</small></span><input type="checkbox" checked /></label>
				</section>
			{:else}
				<section class="evidence-panel"><div class="evidence-source"><span>{selectedDocument?.shortName[0] ?? '✦'}</span><div><b>{selectedDocument?.name ?? 'Combined evidence'}</b><small>{selectedDocument?.type ?? 'Derived'} · {selectedDocument?.source ?? 'Multiple sources'}</small></div><i>Verified</i></div>
					<dl><div><dt>Header</dt><dd><code>{selectedField?.header ?? 'derived'}</code></dd></div><div><dt>Reliability</dt><dd>{selectedDocument?.reliability ?? 97}/100</dd></div><div><dt>Source digest</dt><dd><code>b3:9af0…821d</code></dd></div><div><dt>Blueprint</dt><dd><code>vulnerability-priority@draft</code></dd></div></dl></section>
			{/if}
			<section class="sample-card"><div class="section-title"><b>Sample result</b><span>Candidate 14 of 24</span></div><p>{selected?.title}</p><strong>{selected?.value}</strong><div class="confidence-row"><span>Inference confidence</span><b>{selected?.confidence ?? 97}%</b></div><i><span style={`width:${selected?.confidence ?? 97}%`}></span></i></section>
			{#if selected?.added}<button class="remove-button" type="button" onclick={removeSelected}>Remove synthetic fact</button>{/if}
		</aside>
	</div>
</div>

<style>
	.fact-workbench{height:100vh;min-height:650px;overflow:hidden;display:grid;grid-template-rows:76px minmax(0,1fr);background:var(--black);color:var(--text);font-family:Inter,ui-sans-serif,system-ui,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}
	.fact-header{display:flex;align-items:center;justify-content:space-between;gap:24px;padding:12px 18px 12px 22px;border-bottom:1px solid var(--line);background:rgba(8,13,20,.96)}
	.heading-copy p,.rail-heading p,.inspector-heading p{margin:0 0 5px;color:var(--muted-low);font-size:9px;text-transform:uppercase;letter-spacing:.13em}.heading-copy>div{display:flex;align-items:center;gap:10px}h1{margin:0;font-size:22px;font-weight:650;letter-spacing:-.025em}.heading-copy>div>span{padding:3px 7px;border:1px solid var(--line-strong);border-radius:12px;color:#9fdcff;background:rgba(23,85,122,.18);font-size:9px}.home-picker{display:flex;align-items:center;gap:6px;margin-left:5px;padding-left:12px;border-left:1px solid var(--line);color:var(--muted-low);font-size:8px}.home-picker select{max-width:194px;height:30px;padding:0 25px 0 8px;border:1px solid var(--line);border-radius:7px;outline:none;background:var(--ink);color:var(--text-soft);font:inherit}.home-picker select:focus{border-color:var(--neon-indigo)}
	.header-actions,.mode-switch,.map-tools{display:flex;align-items:center;gap:7px}.header-actions button,.mode-switch button,.map-tools button{cursor:pointer}.mode-switch{padding:3px;border:1px solid var(--line);border-radius:9px;background:var(--black)}.mode-switch button{height:30px;padding:0 10px;border:0;border-radius:6px;background:transparent;color:var(--muted);font-size:10px}.mode-switch button.active{color:#fff;background:var(--ink-raised);box-shadow:inset 0 0 0 1px var(--line-strong)}.quiet-button,.primary-button{height:38px;padding:0 13px;border:1px solid var(--line-strong);border-radius:9px;background:var(--ink)}.primary-button{border-color:var(--neon-indigo);background:linear-gradient(180deg,var(--palette-indigo),#273aa7);box-shadow:0 0 18px rgba(69,90,220,.23)}
	.workbench-grid{min-height:0;display:grid;grid-template-columns:235px minmax(450px,1fr) 282px}.field-rail,.fact-inspector{min-height:0;overflow-y:auto;background:linear-gradient(180deg,var(--black-raised),#070b11)}.field-rail{padding:18px 14px;border-right:1px solid var(--line)}.rail-heading,.inspector-heading,.section-title{display:flex;align-items:center;justify-content:space-between;gap:12px}.rail-heading h2,.inspector-heading h2{margin:0;font-size:18px;font-weight:650;letter-spacing:-.02em}.rail-heading>span{display:grid;place-items:center;width:23px;height:23px;border-radius:50%;background:#162940;color:#9fdcff;font-size:10px}.rail-copy{margin:10px 0 14px;color:var(--muted);font-size:10px;line-height:1.55}
	.field-search{position:relative;display:block}.field-search span{position:absolute;left:10px;top:8px;color:var(--muted)}.field-search input{width:100%;height:34px;padding:0 10px 0 29px;border:1px solid var(--line);border-radius:8px;outline:none;background:var(--ink);color:var(--text);font-size:10px}.field-search input:focus{border-color:var(--neon-indigo)}
	.document-selector{position:relative;margin:10px 0 13px}.document-trigger{display:grid;grid-template-columns:auto minmax(0,1fr) auto;align-items:center;gap:9px;width:100%;padding:8px;border:1px solid var(--line);border-radius:9px;background:#0b131d;color:var(--text);text-align:left;cursor:pointer}.document-trigger:hover,.document-trigger[aria-expanded="true"]{border-color:var(--neon-blue);background:#0d1823}.document-trigger>span:nth-child(2){display:flex;min-width:0;flex-direction:column;gap:3px}.document-trigger small{color:var(--muted-low);font-size:7px;text-transform:uppercase;letter-spacing:.07em}.document-trigger b{overflow:hidden;font-size:9px;font-weight:550;text-overflow:ellipsis;white-space:nowrap}.document-trigger em{color:var(--muted);font-size:10px;font-style:normal}.document-stack{position:relative;width:34px;height:28px}.document-stack i{position:absolute;display:grid;place-items:center;width:24px;height:24px;border:1px solid #235777;border-radius:6px;background:#102a3d;color:#9fdcff;font-size:8px;font-style:normal}.document-stack i:last-child{left:9px;top:4px;border-color:#664022;background:#38271a;color:#ffc58b}.document-menu{position:absolute;z-index:30;top:calc(100% + 6px);left:0;width:340px;padding:8px;border:1px solid var(--line-strong);border-radius:11px;background:rgba(8,13,20,.98);box-shadow:0 22px 60px rgba(0,0,0,.66),0 0 30px rgba(42,142,197,.09);backdrop-filter:blur(14px)}.document-menu header{display:flex;align-items:flex-start;justify-content:space-between;padding:4px 4px 9px;border-bottom:1px solid var(--line)}.document-menu header div{display:flex;flex-direction:column;gap:3px}.document-menu header b{font-size:10px}.document-menu header small{color:var(--muted-low);font-size:8px}.document-menu header button{width:24px;height:24px;border:1px solid var(--line);border-radius:6px;background:var(--ink);color:var(--muted);cursor:pointer}.document-option{display:grid;grid-template-columns:auto 28px minmax(0,1fr) auto;align-items:center;gap:8px;padding:9px 4px;border-bottom:1px solid var(--line);cursor:pointer}.document-option:last-child{border-bottom:0}.document-option input{accent-color:var(--palette-indigo)}.document-option>span{display:grid;place-items:center;width:27px;height:27px;border-radius:7px;background:#173b55;color:#9fdcff;font-size:9px}.document-option>span.orange{background:#3d291d;color:#ffc58b}.document-option>span.coral{background:#3b1d26;color:#ff9aa2}.document-option div{display:flex;min-width:0;flex-direction:column;gap:3px}.document-option b{overflow:hidden;font-size:9px;text-overflow:ellipsis;white-space:nowrap}.document-option small{overflow:hidden;color:var(--muted-low);font-size:7px;text-overflow:ellipsis;white-space:nowrap}.document-option em{color:#9acfa2;font-size:8px;font-style:normal}
	.field-list{display:grid;gap:5px;margin-top:12px}.field-card{position:relative;display:grid;grid-template-columns:13px minmax(0,1fr) auto;align-items:center;gap:7px;width:100%;padding:9px 8px;border:1px solid var(--line);border-radius:8px;background:#0b131d;color:var(--text);text-align:left;cursor:grab}.field-card:hover{border-color:var(--line-strong);background:var(--ink);transform:translateX(2px)}.field-card.mapped{border-left-color:var(--neon-indigo)}.grab{color:var(--muted-low);font-size:11px}.field-copy{display:flex;min-width:0;flex-direction:column}.field-copy b{overflow:hidden;font-size:10px;font-weight:500;text-overflow:ellipsis;white-space:nowrap}.field-copy small{margin-top:3px;overflow:hidden;color:var(--muted-low);font-size:8px;text-overflow:ellipsis;white-space:nowrap}.field-copy code{color:#8ba1b3}.field-type{padding:2px 5px;border-radius:5px;background:#132331;color:#8ba1b3;font-size:7px;text-transform:uppercase}.field-card i{position:absolute;right:-3px;top:-3px;color:var(--neon-indigo);font-size:7px;filter:drop-shadow(0 0 4px var(--neon-indigo))}
	.inference-note{display:flex;gap:9px;margin-top:14px;padding:10px;border:1px solid #384286;border-radius:9px;background:rgba(69,90,220,.1)}.inference-note>span{color:#91a1ff}.inference-note b{font-size:9px}.inference-note p{margin:4px 0 0;color:var(--muted);font-size:8px;line-height:1.45}
	.map-stage{min-width:0;min-height:0;display:grid;grid-template-rows:46px minmax(0,1fr) 34px;background:var(--black)}.map-toolbar{display:flex;align-items:center;justify-content:space-between;padding:0 13px;border-bottom:1px solid var(--line);background:#070c12}.map-identity{display:flex;align-items:center;gap:7px}.map-identity>span{width:7px;height:7px;border-radius:50%;background:var(--neon-blue);box-shadow:0 0 10px var(--neon-blue)}.map-identity b{font-size:10px;font-weight:500}.map-identity small{color:var(--muted-low);font-size:8px}.map-tools{gap:3px}.map-tools button{height:27px;min-width:27px;padding:0 7px;border:1px solid var(--line);border-radius:6px;background:var(--ink);color:var(--muted);font-size:9px}.map-tools button:hover{color:#fff;border-color:var(--line-strong)}.map-tools span{padding:0 4px;color:var(--muted-low);font-size:8px}
	.fact-canvas{position:relative;min-height:0;overflow:hidden;background-color:var(--black);background-image:radial-gradient(#142536 1px,transparent 1px),radial-gradient(circle at 48% 48%,rgba(23,85,122,.12),transparent 38%);background-size:22px 22px,100% 100%;touch-action:none}.fact-canvas.drop-ready{box-shadow:inset 0 0 0 2px var(--neon-blue),inset 0 0 70px rgba(42,142,197,.09)}.canvas-context,.canvas-guide,.key-legend{position:absolute;z-index:20;padding:6px 8px;border:1px solid var(--line);border-radius:7px;background:rgba(8,13,20,.84);color:var(--muted);font-size:8px;backdrop-filter:blur(8px)}.canvas-context{top:12px;left:12px}.canvas-guide{top:12px;right:12px}.key-legend{left:12px;bottom:12px;display:flex;align-items:center;gap:6px}kbd{min-width:17px;padding:2px 4px;border:1px solid var(--line-strong);border-radius:4px;background:var(--ink);color:var(--text-soft);font-family:inherit;text-align:center}.graph-layer{position:absolute;inset:0;transform-origin:50% 50%;transition:transform .16s ease}
	.fact-wires{position:absolute;inset:0;width:100%;height:100%;overflow:visible;pointer-events:none}.wire-underlay{fill:none;stroke:rgba(3,6,10,.94);stroke-width:7}.fact-wire{fill:none;stroke:var(--neon-blue);stroke-width:1.7;stroke-linecap:round;filter:url(#wire-glow)}.fact-wire.support{stroke:var(--palette-coral);stroke-dasharray:5 4}.fact-wire.relation{stroke:var(--palette-orange)}.edge-label{position:absolute;z-index:3;max-width:112px;transform:translate(-50%,-50%)}.edge-label button,.edge-label input{padding:3px 6px;border:1px solid transparent;border-radius:6px;background:rgba(5,10,16,.9);color:var(--muted);font:500 7px/1.2 inherit;white-space:nowrap}.edge-label button{display:block;overflow:hidden;width:112px;cursor:text;text-overflow:ellipsis}.edge-label button:hover{border-color:var(--line-strong);color:var(--text-soft)}.edge-label button span{margin-left:4px;color:var(--neon-blue);opacity:0}.edge-label button:hover span{opacity:1}.edge-label input{width:150px;max-width:150px;border-color:var(--neon-blue);outline:none;color:var(--text);box-shadow:0 0 16px rgba(42,142,197,.2)}
	.map-node{--node-color:var(--neon-indigo);position:absolute;z-index:4;display:flex;align-items:center;gap:8px;width:172px;min-height:66px;padding:9px 10px;border:1px solid color-mix(in srgb,var(--node-color) 65%,transparent);border-radius:11px;transform:translate(-50%,-50%);background:linear-gradient(145deg,#101a26,#090f16);color:var(--text);text-align:left;cursor:grab;box-shadow:0 10px 26px rgba(0,0,0,.48),0 0 18px color-mix(in srgb,var(--node-color) 14%,transparent)}.map-node:hover,.map-node.selected,.map-node:focus-visible{outline:none;border-color:var(--node-color);box-shadow:0 0 0 3px color-mix(in srgb,var(--node-color) 12%,transparent),0 12px 30px rgba(0,0,0,.5),0 0 24px color-mix(in srgb,var(--node-color) 25%,transparent)}.map-node.subject{width:142px;height:142px;flex-direction:column;justify-content:center;border-radius:50%;background:radial-gradient(circle at 34% 25%,#162c40,#090f16 72%);text-align:center}.map-node.derived{--node-color:var(--palette-coral);border-radius:18px 7px}.map-node.relation-node{--node-color:var(--palette-orange)}.map-node.evidence-node{--node-color:var(--neon-blue);border-style:dashed}.map-node.entity-node{--node-color:var(--neon-blue);width:100px;height:100px;flex-direction:column;justify-content:center;border-radius:50%;text-align:center}.node-icon{display:grid;place-items:center;flex:0 0 28px;height:28px;border-radius:8px;background:color-mix(in srgb,var(--node-color) 17%,var(--ink));color:var(--node-color);font-size:17px}.subject .node-icon,.entity-node .node-icon{flex-basis:31px;width:31px}.node-copy{display:flex;min-width:0;flex:1;flex-direction:column;gap:3px}.node-copy small{color:var(--node-color);font-size:7px;text-transform:uppercase;letter-spacing:.12em}.node-copy b{overflow:hidden;font-size:10px;font-weight:600;text-overflow:ellipsis;white-space:nowrap}.node-copy em{overflow:hidden;color:var(--muted);font-family:ui-monospace,monospace;font-size:7px;font-style:normal;text-overflow:ellipsis;white-space:nowrap}.subject .node-copy,.entity-node .node-copy{align-items:center}.subject .node-copy b{font-size:15px;font-weight:650}.confidence{position:absolute;top:5px;right:6px;color:var(--muted-low);font-size:7px}
	.radial-menu{position:absolute;z-index:6;width:0;height:0}.radial-menu button{position:absolute;display:flex;align-items:center;gap:4px;height:26px;padding:0 7px 0 4px;border:1px solid var(--line-strong);border-radius:13px;background:#101923;color:var(--text-soft);cursor:pointer;font-size:7px;box-shadow:0 7px 20px rgba(0,0,0,.45);white-space:nowrap}.radial-menu button:hover{border-color:var(--neon-indigo);color:#fff}.radial-menu button span{display:grid;place-items:center;width:17px;height:17px;border-radius:50%;background:#243752;color:#aeb9ff}.radial-property{transform:translate(-50%,-105px)}.radial-relation{transform:translate(74px,-13px)}.radial-derived{transform:translate(-50%,79px)}.radial-evidence{transform:translate(-145px,-13px)}
	.drop-message{position:absolute;z-index:30;left:50%;top:50%;display:grid;place-items:center;min-width:240px;padding:18px;border:1px dashed var(--neon-blue);border-radius:12px;transform:translate(-50%,-50%);background:rgba(8,20,29,.94);box-shadow:0 0 40px rgba(42,142,197,.18)}.drop-message>span{color:var(--neon-blue);font-size:22px}.drop-message b{margin:6px 0 3px;font-size:10px}.drop-message small{color:var(--muted);font-size:8px}.drop-close{position:absolute;top:7px;right:7px;width:25px;height:25px;border:1px solid var(--line);border-radius:6px;background:var(--ink);color:var(--muted);cursor:pointer}.drop-close:hover{border-color:var(--neon-blue);color:#fff}.map-status{display:flex;align-items:center;gap:12px;padding:0 12px;border-top:1px solid var(--line);background:#070c12;color:var(--muted-low);font-size:8px}.map-status span:not(:first-child){padding-left:12px;border-left:1px solid var(--line)}.map-status p{margin:0 0 0 auto}.status-ready{color:#9acfa2}
	.fact-inspector{padding:19px 17px;border-left:1px solid var(--line)}.inspector-heading h2{font-size:20px}.inspector-heading button{border:0;background:transparent;color:var(--muted);cursor:pointer}.inspector-subtitle{margin:5px 0 10px;color:var(--muted);font-size:9px}.provenance-spotlight{margin-bottom:11px;padding:10px;border:1px solid #20506d;border-radius:10px;background:linear-gradient(145deg,rgba(23,85,122,.16),rgba(9,15,22,.9))}.provenance-main{display:grid;grid-template-columns:30px minmax(0,1fr) auto;align-items:center;gap:8px}.provenance-main>span{display:grid;place-items:center;width:29px;height:29px;border-radius:8px;background:#173b55;color:#9fdcff;font-weight:700}.provenance-main>div{display:flex;min-width:0;flex-direction:column;gap:2px}.provenance-main div small{color:#66bce9;font-size:6px;letter-spacing:.12em}.provenance-main b{overflow:hidden;font-size:9px;text-overflow:ellipsis;white-space:nowrap}.provenance-main p{margin:0;overflow:hidden;color:var(--muted-low);font-size:7px;text-overflow:ellipsis;white-space:nowrap}.provenance-main strong{font-size:14px}.provenance-main strong small{color:var(--muted-low);font-size:7px}.provenance-spotlight>i{display:block;height:3px;margin-top:8px;border-radius:3px;background:var(--line)}.provenance-spotlight>i span{display:block;height:100%;border-radius:inherit;background:linear-gradient(90deg,var(--neon-blue),var(--neon-indigo));box-shadow:0 0 7px var(--neon-blue)}.inspector-tabs{display:flex;gap:15px;border-bottom:1px solid var(--line)}.inspector-tabs button{padding:8px 1px;border:0;border-bottom:2px solid transparent;background:transparent;color:var(--muted);cursor:pointer;font-size:9px}.inspector-tabs button.active{border-color:var(--neon-indigo);color:#fff}.inspector-section{display:grid;gap:11px;padding:15px 0;border-bottom:1px solid var(--line)}.inspector-section label{display:grid;gap:5px;color:var(--muted);font-size:8px}.inspector-section input,.inspector-section select,.code-field{width:100%;min-height:34px;padding:0 9px;border:1px solid var(--line);border-radius:8px;outline:none;background:var(--ink);color:var(--text-soft);font-size:9px}.inspector-section input:focus,.inspector-section select:focus{border-color:var(--neon-indigo)}.field-help{color:var(--muted-low);font-size:7px;line-height:1.4}.predicate-status{display:flex;align-items:center;gap:6px;margin-top:-5px;padding:7px;border:1px solid var(--line);border-radius:7px;color:var(--muted-low);font-size:7px}.predicate-status.good{border-color:#28583b;color:#9acfa2;background:rgba(67,145,91,.08)}.predicate-status.warn{border-color:#6c4b27;color:#ffc58b;background:rgba(236,135,48,.08)}.predicate-status span{font-size:6px}.binding-path{display:flex;align-items:center;gap:5px;min-width:0;padding:8px;border:1px solid var(--line);border-radius:8px;background:var(--ink)}.binding-path span{overflow:hidden;padding:3px 5px;border-radius:5px;background:#132331;color:#9fdcff;font-size:7px;text-overflow:ellipsis;white-space:nowrap}.binding-path b{color:var(--muted-low);font-size:8px}.technical-toggle{justify-self:start;padding:0;border:0;background:transparent;color:#91a1ff;cursor:pointer;font-size:7px}.code-field{display:flex;align-items:center;justify-content:space-between}.code-field code{overflow:hidden;color:#aeb9ff;font-size:8px;text-overflow:ellipsis;white-space:nowrap}.code-field button{border:0;background:transparent;color:var(--muted);cursor:pointer}
	.rule-card,.sample-card{margin-top:14px;padding:12px;border:1px solid #3a4380;border-radius:10px;background:linear-gradient(145deg,rgba(69,90,220,.13),rgba(15,26,38,.72))}.rule-card>div{display:flex;align-items:center;gap:6px}.rule-card>div span{color:#91a1ff}.rule-card b,.section-title b{font-size:9px}.rule-card p{margin:8px 0;color:var(--text-soft);font-size:9px;line-height:1.55}.rule-card button,.section-title button{padding:0;border:0;background:transparent;color:#91a1ff;cursor:pointer;font-size:8px}.inspector-section.compact{gap:0}.section-title{margin-bottom:8px}.section-title>span{color:var(--muted-low);font-size:7px}.switch-row{display:flex!important;align-items:center;justify-content:space-between;padding:9px 0;border-top:1px solid var(--line)}.switch-row>span{display:flex;flex-direction:column;gap:3px}.switch-row b{color:var(--text-soft);font-size:9px}.switch-row small{color:var(--muted-low);font-size:7px}.switch-row input{width:28px;min-height:auto;accent-color:var(--palette-indigo)}
	.evidence-panel{padding-top:15px}.evidence-source{display:flex;align-items:center;gap:8px;padding:10px;border:1px solid var(--line);border-radius:9px;background:var(--ink)}.evidence-source>span{display:grid;place-items:center;width:27px;height:27px;border-radius:7px;background:#173b55;color:#9fdcff}.evidence-source div{display:flex;min-width:0;flex-direction:column}.evidence-source b{overflow:hidden;font-size:9px;text-overflow:ellipsis;white-space:nowrap}.evidence-source small{margin-top:3px;overflow:hidden;color:var(--muted-low);font-size:7px;text-overflow:ellipsis;white-space:nowrap}.evidence-source i{margin-left:auto;color:#9acfa2;font-size:7px;font-style:normal}.evidence-panel dl{margin:12px 0}.evidence-panel dl div{display:flex;justify-content:space-between;padding:8px 0;border-bottom:1px solid var(--line);font-size:8px}.evidence-panel dt{color:var(--muted)}.evidence-panel dd{margin:0;color:var(--text-soft)}.sample-card{border-color:var(--line);background:var(--ink)}.sample-card>p{margin:10px 0 3px;color:var(--muted);font-size:8px}.sample-card>strong{font-size:19px;font-weight:650}.confidence-row{display:flex;justify-content:space-between;margin-top:13px;color:var(--muted);font-size:7px}.sample-card>i{display:block;height:3px;margin-top:6px;border-radius:3px;background:var(--line)}.sample-card>i span{display:block;height:100%;border-radius:inherit;background:linear-gradient(90deg,var(--neon-blue),var(--neon-indigo));box-shadow:0 0 8px var(--neon-indigo)}.remove-button{width:100%;margin-top:12px;padding:9px;border:1px solid #68313a;border-radius:8px;background:rgba(223,74,86,.08);color:#ff9aa2;cursor:pointer;font-size:8px}
	@media(max-width:1260px){.fact-workbench{grid-template-rows:88px minmax(0,1fr)}.workbench-grid{grid-template-columns:220px minmax(430px,1fr) 260px}.field-rail{padding-inline:11px}.map-node{width:154px}.heading-copy>div{flex-wrap:wrap;row-gap:4px}.home-picker{flex-basis:100%;margin:0;padding:0;border:0}.home-picker select{height:24px;max-width:210px}.header-actions{flex-shrink:0}}
	@media(max-width:1080px){.fact-header{align-items:flex-start}.header-actions{flex-wrap:wrap;justify-content:flex-end}.workbench-grid{grid-template-columns:220px minmax(480px,1fr)}.fact-inspector{display:none}}
	@media(max-width:760px){.fact-workbench{grid-template-rows:auto 1fr}.fact-header{flex-direction:column}.header-actions{justify-content:flex-start}.workbench-grid{display:block}.field-rail{max-height:275px;border-right:0;border-bottom:1px solid var(--line)}.map-stage{min-height:650px}.map-status span:not(:first-child){display:none}}
</style>
