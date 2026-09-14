<script lang="ts">
	import SymbolGlyph from '$lib/builder/SymbolGlyph.svelte';

	type ViewMode = 'blueprint' | 'preview';
	type NodeKind = 'subject' | 'fact' | 'derived' | 'relation' | 'entity';
	type AddKind = 'property' | 'relationship' | 'derived' | 'evidence';
	type CandidateField = {
		id: string; group: 'EPSS' | 'CISA KEV'; header: string; label: string;
		type: string; value: string; confidence: number; semantic: string;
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

	const fields: CandidateField[] = [
		{ id: 'cve', group: 'EPSS', header: 'cve', label: 'CVE identity', type: 'identity', value: 'CVE-2026-12345', confidence: 99, semantic: 'vulnerability identifier' },
		{ id: 'epss', group: 'EPSS', header: 'epss', label: 'EPSS probability', type: 'decimal', value: '0.978', confidence: 98, semantic: 'exploitation probability' },
		{ id: 'percentile', group: 'EPSS', header: 'percentile', label: 'EPSS percentile', type: 'decimal', value: '0.994', confidence: 96, semantic: 'probability percentile' },
		{ id: 'kev-cve', group: 'CISA KEV', header: 'cveID', label: 'CVE identity', type: 'identity', value: 'CVE-2026-12345', confidence: 99, semantic: 'vulnerability identifier' },
		{ id: 'known', group: 'CISA KEV', header: 'knownRansomwareCampaignUse', label: 'Known exploited', type: 'boolean', value: 'true', confidence: 94, semantic: 'exploitation observation' },
		{ id: 'vendor', group: 'CISA KEV', header: 'vendorProject', label: 'Vendor', type: 'entity', value: 'Fortinet', confidence: 91, semantic: 'organization identity' },
		{ id: 'product', group: 'CISA KEV', header: 'product', label: 'Affected product', type: 'entity', value: 'FortiOS', confidence: 92, semantic: 'software identity' },
		{ id: 'due', group: 'CISA KEV', header: 'dueDate', label: 'Remediation due', type: 'date', value: '2026-09-30', confidence: 97, semantic: 'effective date' }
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
		{ id: 'subject-probability', from: 'vulnerability', to: 'probability', label: 'has score' },
		{ id: 'subject-percentile', from: 'vulnerability', to: 'percentile-fact', label: 'has percentile' },
		{ id: 'subject-exploited', from: 'vulnerability', to: 'exploited', label: 'observed as' },
		{ id: 'subject-affects', from: 'vulnerability', to: 'affects', label: 'relationship', kind: 'relation' },
		{ id: 'affects-software', from: 'affects', to: 'fortios', label: 'object', kind: 'relation' },
		{ id: 'probability-priority', from: 'probability', to: 'priority', label: 'supports', kind: 'support' },
		{ id: 'exploited-priority', from: 'exploited', to: 'priority', label: 'supports', kind: 'support' }
	];

	let viewMode = $state<ViewMode>('blueprint');
	let nodes = $state(initialNodes.map((node) => ({ ...node })));
	let edges = $state(initialEdges.map((edge) => ({ ...edge })));
	let selectedId = $state('vulnerability');
	let radialOpen = $state(true);
	let armedKind = $state<AddKind | null>(null);
	let draggedField = $state<CandidateField | null>(null);
	let fieldQuery = $state('');
	let sourceFilter = $state<'all' | 'EPSS' | 'CISA KEV'>('all');
	let inspectorTab = $state<'rule' | 'evidence'>('rule');
	let canvas = $state<HTMLDivElement | null>(null);
	let dragSession = $state<{ id: string; pointerId: number } | null>(null);
	let toast = $state('Synthetic preview · nothing on this page is saved');

	let selected = $derived(nodes.find((node) => node.id === selectedId) ?? nodes[0]);
	let visibleFields = $derived(fields.filter((field) => {
		const sourceMatches = sourceFilter === 'all' || field.group === sourceFilter;
		const query = fieldQuery.trim().toLowerCase();
		return sourceMatches && (!query || `${field.header} ${field.label} ${field.semantic}`.toLowerCase().includes(query));
	}));
	let mappedFields = $derived(new Set(nodes.flatMap((node) => node.fieldRef ? [node.fieldRef] : [])));

	function nodeById(id: string) { return nodes.find((node) => node.id === id); }
	function wirePath(edge: FactEdge) {
		const from = nodeById(edge.from); const to = nodeById(edge.to);
		if (!from || !to) return '';
		const bend = Math.max(5, Math.abs(to.x - from.x) * .42);
		const direction = to.x >= from.x ? 1 : -1;
		return `M ${from.x} ${from.y} C ${from.x + bend * direction} ${from.y}, ${to.x - bend * direction} ${to.y}, ${to.x} ${to.y}`;
	}
	function edgeMidpoint(edge: FactEdge) {
		const from = nodeById(edge.from); const to = nodeById(edge.to);
		return from && to ? { x: (from.x + to.x) / 2, y: (from.y + to.y) / 2 } : { x: 0, y: 0 };
	}
	function arm(kind: AddKind) {
		armedKind = kind; radialOpen = false;
		toast = `${kind[0].toUpperCase()}${kind.slice(1)} armed · drag a candidate field onto the map`;
	}
	function beginFieldDrag(event: DragEvent, field: CandidateField) {
		draggedField = field;
		event.dataTransfer?.setData('text/x-vux-field', field.id);
		if (event.dataTransfer) event.dataTransfer.effectAllowed = 'copy';
	}
	function addFieldAt(field: CandidateField, x: number, y: number) {
		const kind: NodeKind = armedKind === 'derived' ? 'derived' : armedKind === 'relationship' || field.type === 'entity' ? 'relation' : 'fact';
		const id = `draft-${field.id}-${nodes.length}`;
		const wrapper = field.type === 'decimal' ? ['decimal(', ')'] : ['', ''];
		nodes = [...nodes, {
			id, kind, title: field.label, binding: `${wrapper[0]}candidate.${field.header}${wrapper[1]}`,
			value: field.value, x, y, fieldRef: field.id,
			rule: `Use ${field.label.toLowerCase()} from the inferred ${field.group} candidate.`,
			source: `${field.group} · ${field.header}`, confidence: field.confidence, added: true
		}];
		edges = [...edges, {
			id: `edge-${id}`, from: kind === 'derived' ? selectedId : 'vulnerability', to: id,
			label: kind === 'derived' ? 'supports' : kind === 'relation' ? 'relationship' : 'has fact',
			kind: kind === 'derived' ? 'support' : kind === 'relation' ? 'relation' : undefined
		}];
		selectedId = id; armedKind = null; toast = `${field.label} added to the synthetic map`;
	}
	function dropField(event: DragEvent) {
		event.preventDefault();
		const id = event.dataTransfer?.getData('text/x-vux-field');
		const field = fields.find((item) => item.id === id) ?? draggedField;
		const rect = canvas?.getBoundingClientRect();
		if (!field || !rect) return;
		addFieldAt(field,
			Math.min(93, Math.max(7, ((event.clientX - rect.left) / rect.width) * 100)),
			Math.min(90, Math.max(10, ((event.clientY - rect.top) / rect.height) * 100)));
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
		const x = Math.min(94, Math.max(6, ((event.clientX - rect.left) / rect.width) * 100));
		const y = Math.min(91, Math.max(9, ((event.clientY - rect.top) / rect.height) * 100));
		nodes = nodes.map((node) => node.id === dragSession?.id ? { ...node, x, y } : node);
	}
	function resetMap() {
		nodes = initialNodes.map((node) => ({ ...node })); edges = initialEdges.map((edge) => ({ ...edge }));
		selectedId = 'vulnerability'; radialOpen = true; armedKind = null; toast = 'Synthetic layout reset';
	}
	function removeSelected() {
		if (!selected?.added) return;
		nodes = nodes.filter((node) => node.id !== selectedId);
		edges = edges.filter((edge) => edge.from !== selectedId && edge.to !== selectedId);
		selectedId = 'vulnerability'; toast = 'Synthetic fact removed';
	}
	function handleKeydown(event: KeyboardEvent) {
		const target = event.target as HTMLElement | null;
		if (target && ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName)) return;
		if (event.metaKey || event.ctrlKey || event.altKey) return;
		const key = event.key.toLowerCase();
		if (key === 'p') arm('property'); else if (key === 'r') arm('relationship');
		else if (key === 'd') arm('derived'); else if (key === 'e') arm('evidence');
		else if (key === 'escape') { armedKind = null; radialOpen = false; toast = 'Action cancelled'; }
	}
</script>

<svelte:window onkeydown={handleKeydown} />
<svelte:head><title>Fact Map · vux</title></svelte:head>

<div class="fact-workbench">
	<header class="fact-header">
		<div class="heading-copy"><p>Fact maps / Cyber vulnerability priority</p><div><h1>Vulnerability priority</h1><span>Draft</span></div></div>
		<div class="header-actions">
			<div class="mode-switch" aria-label="Canvas display">
				<button class:active={viewMode === 'blueprint'} type="button" onclick={() => (viewMode = 'blueprint')}>Blueprint</button>
				<button class:active={viewMode === 'preview'} type="button" onclick={() => (viewMode = 'preview')}>Sample preview</button>
			</div>
			<button class="quiet-button" type="button" onclick={() => (toast = 'Synthetic draft saved for this preview')}>Save draft</button>
			<button class="primary-button" type="button" onclick={() => { viewMode = 'preview'; toast = 'Previewing 24 synthetic candidate groups'; }}>Preview 24 candidates</button>
		</div>
	</header>

	<div class="workbench-grid">
		<aside class="field-rail">
			<div class="rail-heading"><div><p>Candidate vocabulary</p><h2>Inferred fields</h2></div><span>8</span></div>
			<p class="rail-copy">Drag a field onto the map. Vux has already inferred its type and likely meaning.</p>
			<label class="field-search"><span>⌕</span><input bind:value={fieldQuery} aria-label="Search candidate fields" placeholder="Find a header…" /></label>
			<div class="source-tabs">
				<button class:active={sourceFilter === 'all'} type="button" onclick={() => (sourceFilter = 'all')}>All</button>
				<button class:active={sourceFilter === 'EPSS'} type="button" onclick={() => (sourceFilter = 'EPSS')}>EPSS</button>
				<button class:active={sourceFilter === 'CISA KEV'} type="button" onclick={() => (sourceFilter = 'CISA KEV')}>KEV</button>
			</div>
			<div class="source-summary"><span class="source-mark">E</span><div><b>EPSS daily scores</b><small>CSV.gz · 318k rows · direct</small></div><i>✓</i></div>
			<div class="source-summary kev"><span class="source-mark">K</span><div><b>CISA KEV catalog</b><small>CSV · 1.4k rows · direct</small></div><i>✓</i></div>
			<div class="field-list">
				{#each visibleFields as field (field.id)}
					<button class="field-card" class:mapped={mappedFields.has(field.id)} type="button" draggable="true"
						ondragstart={(event) => beginFieldDrag(event, field)}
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
				<div class="map-identity"><span></span><b>Vulnerability facts</b><small>7 rules · 2 sources</small></div>
				<div class="map-tools"><button type="button" title="Undo">↶</button><button type="button" title="Redo">↷</button><button type="button" onclick={resetMap}>Reset</button><button type="button">−</button><span>86%</span><button type="button">＋</button></div>
			</div>
			<div class="fact-canvas" class:drop-ready={draggedField !== null} bind:this={canvas} role="application" aria-label="Synthetic vulnerability fact map"
				ondragover={(event) => { event.preventDefault(); if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy'; }} ondrop={dropField}
				onpointermove={moveNode} onpointerup={() => (dragSession = null)} onpointercancel={() => (dragSession = null)}>
				<div class="canvas-context"><span class="live-dot"></span>{viewMode === 'blueprint' ? 'Blueprint rules' : 'CVE-2026-12345 preview'}</div>
				<div class="canvas-guide">Drag nodes to arrange · drag headers to create facts</div>
				<svg class="fact-wires" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
					<defs><filter id="wire-glow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation=".5" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
					{#each edges as edge (edge.id)}
						<path class="wire-underlay" d={wirePath(edge)} vector-effect="non-scaling-stroke" />
						<path class="fact-wire" class:support={edge.kind === 'support'} class:relation={edge.kind === 'relation'} d={wirePath(edge)} vector-effect="non-scaling-stroke" />
						{@const midpoint = edgeMidpoint(edge)}<text x={midpoint.x} y={midpoint.y - 1.3}>{edge.label}</text>
					{/each}
				</svg>
				{#each nodes as node (node.id)}
					<button class="map-node" class:subject={node.kind === 'subject'} class:derived={node.kind === 'derived'} class:relation-node={node.kind === 'relation'} class:entity-node={node.kind === 'entity'} class:selected={selectedId === node.id}
						type="button" style={`left:${node.x}%; top:${node.y}%`} onpointerdown={(event) => startNodeDrag(event, node.id)}
						onclick={(event) => { event.stopPropagation(); selectedId = node.id; if (node.kind === 'subject') radialOpen = !radialOpen; }}>
						<span class="node-icon">{#if node.kind === 'subject'}◇{:else if node.kind === 'derived'}✦{:else if node.kind === 'relation'}↗{:else if node.kind === 'entity'}⬡{:else}<SymbolGlyph kind="fact" size={19} />{/if}</span>
						<span class="node-copy"><small>{node.kind === 'subject' ? 'Central subject' : node.kind === 'derived' ? 'Derived fact' : node.kind === 'relation' ? 'Relationship fact' : node.kind === 'entity' ? 'Entity' : 'Property fact'}</small><b>{node.title}</b><em>{viewMode === 'preview' ? node.value : node.binding}</em></span>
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
				{#if draggedField || armedKind}<div class="drop-message"><span>＋</span><b>{draggedField ? `Drop ${draggedField.label}` : `Drag a field to create a ${armedKind}`}</b><small>The saved blueprint will contain an explicit mapping.</small></div>{/if}
				<div class="key-legend"><kbd>P</kbd> property <kbd>R</kbd> relationship <kbd>D</kbd> derived <kbd>E</kbd> evidence</div>
			</div>
			<footer class="map-status"><span class="status-ready">● Ready to preview</span><span>7 fact rules</span><span>2 source candidates</span><span>1 derived fact</span><p>{toast}</p></footer>
		</main>

		<aside class="fact-inspector">
			<div class="inspector-heading"><div><p>Selected {selected?.kind ?? 'node'}</p><h2>{selected?.title}</h2></div><button type="button" aria-label="More options">•••</button></div>
			<p class="inspector-subtitle">{selected?.source}</p>
			<div class="inspector-tabs"><button class:active={inspectorTab === 'rule'} type="button" onclick={() => (inspectorTab = 'rule')}>Rule</button><button class:active={inspectorTab === 'evidence'} type="button" onclick={() => (inspectorTab = 'evidence')}>Evidence</button></div>
			{#if inspectorTab === 'rule'}
				<section class="inspector-section">
					<label>Fact kind<select><option>{selected?.kind === 'subject' ? 'Subject identity' : selected?.kind === 'derived' ? 'Derived fact' : selected?.kind === 'relation' ? 'Relationship' : selected?.kind === 'entity' ? 'Entity identity' : 'Property'}</option></select></label>
					<label>Semantic name<input value={selected?.title ?? ''} /></label>
					<label>Candidate binding<div class="code-field"><code>{selected?.binding}</code><button type="button">⌘</button></div></label>
				</section>
				<section class="rule-card"><div><span>✦</span><b>Plain-language rule</b></div><p>{selected?.rule}</p><button type="button" onclick={() => (toast = 'Rule editor opened in synthetic mode')}>Edit operations</button></section>
				<section class="inspector-section compact">
					<div class="section-title"><b>Behavior</b><button type="button">Advanced</button></div>
					<label class="switch-row"><span><b>Require evidence</b><small>Do not establish without a source.</small></span><input type="checkbox" checked /></label>
					<label class="switch-row"><span><b>Track changes</b><small>Supersede when the value changes.</small></span><input type="checkbox" checked /></label>
				</section>
			{:else}
				<section class="evidence-panel"><div class="evidence-source"><span>{selected?.source?.startsWith('EPSS') ? 'E' : 'K'}</span><div><b>{selected?.source?.split(' · ')[0]}</b><small>Immutable candidate source</small></div><i>Verified</i></div>
					<dl><div><dt>Header</dt><dd><code>{selected?.source?.split(' · ')[1] ?? 'derived'}</code></dd></div><div><dt>Source digest</dt><dd><code>b3:9af0…821d</code></dd></div><div><dt>Blueprint</dt><dd><code>vulnerability-priority@draft</code></dd></div></dl></section>
			{/if}
			<section class="sample-card"><div class="section-title"><b>Sample result</b><span>Candidate 14 of 24</span></div><p>{selected?.title}</p><strong>{selected?.value}</strong><div class="confidence-row"><span>Inference confidence</span><b>{selected?.confidence ?? 97}%</b></div><i><span style={`width:${selected?.confidence ?? 97}%`}></span></i></section>
			{#if selected?.added}<button class="remove-button" type="button" onclick={removeSelected}>Remove synthetic fact</button>{/if}
		</aside>
	</div>
</div>

<style>
	.fact-workbench{height:100vh;min-height:650px;overflow:hidden;display:grid;grid-template-rows:76px minmax(0,1fr);background:var(--black);color:var(--text)}
	.fact-header{display:flex;align-items:center;justify-content:space-between;gap:24px;padding:12px 18px 12px 22px;border-bottom:1px solid var(--line);background:rgba(8,13,20,.96)}
	.heading-copy p,.rail-heading p,.inspector-heading p{margin:0 0 5px;color:var(--muted-low);font-size:9px;text-transform:uppercase;letter-spacing:.13em}.heading-copy>div{display:flex;align-items:center;gap:10px}h1{margin:0;font-family:Georgia,serif;font-size:24px;font-weight:500}.heading-copy span{padding:3px 7px;border:1px solid var(--line-strong);border-radius:12px;color:#9fdcff;background:rgba(23,85,122,.18);font-size:9px}
	.header-actions,.mode-switch,.map-tools{display:flex;align-items:center;gap:7px}.header-actions button,.mode-switch button,.map-tools button{cursor:pointer}.mode-switch{padding:3px;border:1px solid var(--line);border-radius:9px;background:var(--black)}.mode-switch button{height:30px;padding:0 10px;border:0;border-radius:6px;background:transparent;color:var(--muted);font-size:10px}.mode-switch button.active{color:#fff;background:var(--ink-raised);box-shadow:inset 0 0 0 1px var(--line-strong)}.quiet-button,.primary-button{height:38px;padding:0 13px;border:1px solid var(--line-strong);border-radius:9px;background:var(--ink)}.primary-button{border-color:var(--neon-indigo);background:linear-gradient(180deg,var(--palette-indigo),#273aa7);box-shadow:0 0 18px rgba(69,90,220,.23)}
	.workbench-grid{min-height:0;display:grid;grid-template-columns:235px minmax(450px,1fr) 270px}.field-rail,.fact-inspector{min-height:0;overflow-y:auto;background:linear-gradient(180deg,var(--black-raised),#070b11)}.field-rail{padding:18px 14px;border-right:1px solid var(--line)}.rail-heading,.inspector-heading,.section-title{display:flex;align-items:center;justify-content:space-between;gap:12px}.rail-heading h2,.inspector-heading h2{margin:0;font-family:Georgia,serif;font-size:19px;font-weight:500}.rail-heading>span{display:grid;place-items:center;width:23px;height:23px;border-radius:50%;background:#162940;color:#9fdcff;font-size:10px}.rail-copy{margin:10px 0 14px;color:var(--muted);font-size:10px;line-height:1.55}
	.field-search{position:relative;display:block}.field-search span{position:absolute;left:10px;top:8px;color:var(--muted)}.field-search input{width:100%;height:34px;padding:0 10px 0 29px;border:1px solid var(--line);border-radius:8px;outline:none;background:var(--ink);color:var(--text);font-size:10px}.field-search input:focus{border-color:var(--neon-indigo)}.source-tabs{display:flex;gap:4px;margin:10px 0 13px}.source-tabs button{padding:5px 8px;border:0;border-radius:6px;background:transparent;color:var(--muted);cursor:pointer;font-size:9px}.source-tabs button.active{background:rgba(69,90,220,.16);color:#aeb9ff}
	.source-summary{display:flex;align-items:center;gap:8px;margin-bottom:6px;padding:9px;border:1px solid #19405a;border-radius:9px;background:rgba(23,85,122,.1)}.source-summary.kev{border-color:#53352a;background:rgba(236,135,48,.07)}.source-mark{display:grid;place-items:center;flex:0 0 25px;height:25px;border-radius:7px;background:#173b55;color:#9fdcff;font-family:Georgia,serif}.kev .source-mark{background:#3d291d;color:#ffc58b}.source-summary div{display:flex;min-width:0;flex-direction:column}.source-summary b{overflow:hidden;font-size:10px;font-weight:600;text-overflow:ellipsis;white-space:nowrap}.source-summary small{margin-top:3px;color:var(--muted-low);font-size:8px}.source-summary i{margin-left:auto;color:var(--status-good);font-size:10px;font-style:normal}
	.field-list{display:grid;gap:5px;margin-top:12px}.field-card{position:relative;display:grid;grid-template-columns:13px minmax(0,1fr) auto;align-items:center;gap:7px;width:100%;padding:9px 8px;border:1px solid var(--line);border-radius:8px;background:#0b131d;color:var(--text);text-align:left;cursor:grab}.field-card:hover{border-color:var(--line-strong);background:var(--ink);transform:translateX(2px)}.field-card.mapped{border-left-color:var(--neon-indigo)}.grab{color:var(--muted-low);font-size:11px}.field-copy{display:flex;min-width:0;flex-direction:column}.field-copy b{overflow:hidden;font-size:10px;font-weight:500;text-overflow:ellipsis;white-space:nowrap}.field-copy small{margin-top:3px;overflow:hidden;color:var(--muted-low);font-size:8px;text-overflow:ellipsis;white-space:nowrap}.field-copy code{color:#8ba1b3}.field-type{padding:2px 5px;border-radius:5px;background:#132331;color:#8ba1b3;font-size:7px;text-transform:uppercase}.field-card i{position:absolute;right:-3px;top:-3px;color:var(--neon-indigo);font-size:7px;filter:drop-shadow(0 0 4px var(--neon-indigo))}
	.inference-note{display:flex;gap:9px;margin-top:14px;padding:10px;border:1px solid #384286;border-radius:9px;background:rgba(69,90,220,.1)}.inference-note>span{color:#91a1ff}.inference-note b{font-size:9px}.inference-note p{margin:4px 0 0;color:var(--muted);font-size:8px;line-height:1.45}
	.map-stage{min-width:0;min-height:0;display:grid;grid-template-rows:46px minmax(0,1fr) 34px;background:var(--black)}.map-toolbar{display:flex;align-items:center;justify-content:space-between;padding:0 13px;border-bottom:1px solid var(--line);background:#070c12}.map-identity{display:flex;align-items:center;gap:7px}.map-identity>span{width:7px;height:7px;border-radius:50%;background:var(--neon-blue);box-shadow:0 0 10px var(--neon-blue)}.map-identity b{font-size:10px;font-weight:500}.map-identity small{color:var(--muted-low);font-size:8px}.map-tools{gap:3px}.map-tools button{height:27px;min-width:27px;padding:0 7px;border:1px solid var(--line);border-radius:6px;background:var(--ink);color:var(--muted);font-size:9px}.map-tools button:hover{color:#fff;border-color:var(--line-strong)}.map-tools span{padding:0 4px;color:var(--muted-low);font-size:8px}
	.fact-canvas{position:relative;min-height:0;overflow:hidden;background-color:var(--black);background-image:radial-gradient(#142536 1px,transparent 1px),radial-gradient(circle at 48% 48%,rgba(23,85,122,.12),transparent 38%);background-size:22px 22px,100% 100%;touch-action:none}.fact-canvas.drop-ready{box-shadow:inset 0 0 0 2px var(--neon-blue),inset 0 0 70px rgba(42,142,197,.09)}.canvas-context,.canvas-guide,.key-legend{position:absolute;z-index:7;padding:6px 8px;border:1px solid var(--line);border-radius:7px;background:rgba(8,13,20,.84);color:var(--muted);font-size:8px;backdrop-filter:blur(8px)}.canvas-context{top:12px;left:12px}.canvas-guide{top:12px;right:12px}.key-legend{left:12px;bottom:12px;display:flex;align-items:center;gap:6px}kbd{min-width:17px;padding:2px 4px;border:1px solid var(--line-strong);border-radius:4px;background:var(--ink);color:var(--text-soft);font-family:inherit;text-align:center}
	.fact-wires{position:absolute;inset:0;width:100%;height:100%;overflow:visible;pointer-events:none}.wire-underlay{fill:none;stroke:rgba(3,6,10,.94);stroke-width:7}.fact-wire{fill:none;stroke:var(--neon-blue);stroke-width:1.7;stroke-linecap:round;filter:url(#wire-glow)}.fact-wire.support{stroke:var(--palette-coral);stroke-dasharray:5 4}.fact-wire.relation{stroke:var(--palette-orange)}.fact-wires text{fill:var(--muted-low);font-size:1.5px;text-anchor:middle;paint-order:stroke;stroke:var(--black);stroke-width:.9px}
	.map-node{--node-color:var(--neon-indigo);position:absolute;z-index:4;display:flex;align-items:center;gap:8px;width:172px;min-height:66px;padding:9px 10px;border:1px solid color-mix(in srgb,var(--node-color) 65%,transparent);border-radius:11px;transform:translate(-50%,-50%);background:linear-gradient(145deg,#101a26,#090f16);color:var(--text);text-align:left;cursor:grab;box-shadow:0 10px 26px rgba(0,0,0,.48),0 0 18px color-mix(in srgb,var(--node-color) 14%,transparent)}.map-node:hover,.map-node.selected{border-color:var(--node-color);box-shadow:0 0 0 3px color-mix(in srgb,var(--node-color) 12%,transparent),0 12px 30px rgba(0,0,0,.5),0 0 24px color-mix(in srgb,var(--node-color) 25%,transparent)}.map-node.subject{width:142px;height:142px;flex-direction:column;justify-content:center;border-radius:50%;background:radial-gradient(circle at 34% 25%,#162c40,#090f16 72%);text-align:center}.map-node.derived{--node-color:var(--palette-coral);border-radius:18px 7px}.map-node.relation-node{--node-color:var(--palette-orange)}.map-node.entity-node{--node-color:var(--neon-blue);width:100px;height:100px;flex-direction:column;justify-content:center;border-radius:50%;text-align:center}.node-icon{display:grid;place-items:center;flex:0 0 28px;height:28px;border-radius:8px;background:color-mix(in srgb,var(--node-color) 17%,var(--ink));color:var(--node-color);font-size:17px}.subject .node-icon,.entity-node .node-icon{flex-basis:31px;width:31px}.node-copy{display:flex;min-width:0;flex:1;flex-direction:column;gap:3px}.node-copy small{color:var(--node-color);font-size:7px;text-transform:uppercase;letter-spacing:.12em}.node-copy b{overflow:hidden;font-size:10px;font-weight:600;text-overflow:ellipsis;white-space:nowrap}.node-copy em{overflow:hidden;color:var(--muted);font-family:ui-monospace,monospace;font-size:7px;font-style:normal;text-overflow:ellipsis;white-space:nowrap}.subject .node-copy,.entity-node .node-copy{align-items:center}.subject .node-copy b{font-family:Georgia,serif;font-size:15px;font-weight:500}.confidence{position:absolute;top:5px;right:6px;color:var(--muted-low);font-size:7px}
	.radial-menu{position:absolute;z-index:6;width:0;height:0}.radial-menu button{position:absolute;display:flex;align-items:center;gap:4px;height:26px;padding:0 7px 0 4px;border:1px solid var(--line-strong);border-radius:13px;background:#101923;color:var(--text-soft);cursor:pointer;font-size:7px;box-shadow:0 7px 20px rgba(0,0,0,.45);white-space:nowrap}.radial-menu button:hover{border-color:var(--neon-indigo);color:#fff}.radial-menu button span{display:grid;place-items:center;width:17px;height:17px;border-radius:50%;background:#243752;color:#aeb9ff}.radial-property{transform:translate(-50%,-105px)}.radial-relation{transform:translate(74px,-13px)}.radial-derived{transform:translate(-50%,79px)}.radial-evidence{transform:translate(-145px,-13px)}
	.drop-message{position:absolute;z-index:9;left:50%;top:50%;display:grid;place-items:center;min-width:240px;padding:18px;border:1px dashed var(--neon-blue);border-radius:12px;transform:translate(-50%,-50%);background:rgba(8,20,29,.94);box-shadow:0 0 40px rgba(42,142,197,.18);pointer-events:none}.drop-message>span{color:var(--neon-blue);font-size:22px}.drop-message b{margin:6px 0 3px;font-size:10px}.drop-message small{color:var(--muted);font-size:8px}.map-status{display:flex;align-items:center;gap:12px;padding:0 12px;border-top:1px solid var(--line);background:#070c12;color:var(--muted-low);font-size:8px}.map-status span:not(:first-child){padding-left:12px;border-left:1px solid var(--line)}.map-status p{margin:0 0 0 auto}.status-ready{color:#9acfa2}
	.fact-inspector{padding:19px 17px;border-left:1px solid var(--line)}.inspector-heading h2{font-size:21px}.inspector-heading button{border:0;background:transparent;color:var(--muted);cursor:pointer}.inspector-subtitle{margin:5px 0 16px;color:var(--muted);font-size:9px}.inspector-tabs{display:flex;gap:15px;border-bottom:1px solid var(--line)}.inspector-tabs button{padding:8px 1px;border:0;border-bottom:2px solid transparent;background:transparent;color:var(--muted);cursor:pointer;font-size:9px}.inspector-tabs button.active{border-color:var(--neon-indigo);color:#fff}.inspector-section{display:grid;gap:11px;padding:15px 0;border-bottom:1px solid var(--line)}.inspector-section label{display:grid;gap:5px;color:var(--muted);font-size:8px}.inspector-section input,.inspector-section select,.code-field{width:100%;min-height:34px;padding:0 9px;border:1px solid var(--line);border-radius:8px;outline:none;background:var(--ink);color:var(--text-soft);font-size:9px}.inspector-section input:focus,.inspector-section select:focus{border-color:var(--neon-indigo)}.code-field{display:flex;align-items:center;justify-content:space-between}.code-field code{overflow:hidden;color:#aeb9ff;font-size:8px;text-overflow:ellipsis;white-space:nowrap}.code-field button{border:0;background:transparent;color:var(--muted)}
	.rule-card,.sample-card{margin-top:14px;padding:12px;border:1px solid #3a4380;border-radius:10px;background:linear-gradient(145deg,rgba(69,90,220,.13),rgba(15,26,38,.72))}.rule-card>div{display:flex;align-items:center;gap:6px}.rule-card>div span{color:#91a1ff}.rule-card b,.section-title b{font-size:9px}.rule-card p{margin:8px 0;color:var(--text-soft);font-size:9px;line-height:1.55}.rule-card button,.section-title button{padding:0;border:0;background:transparent;color:#91a1ff;cursor:pointer;font-size:8px}.inspector-section.compact{gap:0}.section-title{margin-bottom:8px}.section-title>span{color:var(--muted-low);font-size:7px}.switch-row{display:flex!important;align-items:center;justify-content:space-between;padding:9px 0;border-top:1px solid var(--line)}.switch-row>span{display:flex;flex-direction:column;gap:3px}.switch-row b{color:var(--text-soft);font-size:9px}.switch-row small{color:var(--muted-low);font-size:7px}.switch-row input{width:28px;min-height:auto;accent-color:var(--palette-indigo)}
	.evidence-panel{padding-top:15px}.evidence-source{display:flex;align-items:center;gap:8px;padding:10px;border:1px solid var(--line);border-radius:9px;background:var(--ink)}.evidence-source>span{display:grid;place-items:center;width:27px;height:27px;border-radius:7px;background:#173b55;color:#9fdcff;font-family:Georgia,serif}.evidence-source div{display:flex;flex-direction:column}.evidence-source b{font-size:9px}.evidence-source small{margin-top:3px;color:var(--muted-low);font-size:7px}.evidence-source i{margin-left:auto;color:#9acfa2;font-size:7px;font-style:normal}.evidence-panel dl{margin:12px 0}.evidence-panel dl div{display:flex;justify-content:space-between;padding:8px 0;border-bottom:1px solid var(--line);font-size:8px}.evidence-panel dt{color:var(--muted)}.evidence-panel dd{margin:0;color:var(--text-soft)}.sample-card{border-color:var(--line);background:var(--ink)}.sample-card>p{margin:10px 0 3px;color:var(--muted);font-size:8px}.sample-card>strong{font-family:Georgia,serif;font-size:19px;font-weight:500}.confidence-row{display:flex;justify-content:space-between;margin-top:13px;color:var(--muted);font-size:7px}.sample-card>i{display:block;height:3px;margin-top:6px;border-radius:3px;background:var(--line)}.sample-card>i span{display:block;height:100%;border-radius:inherit;background:linear-gradient(90deg,var(--neon-blue),var(--neon-indigo));box-shadow:0 0 8px var(--neon-indigo)}.remove-button{width:100%;margin-top:12px;padding:9px;border:1px solid #68313a;border-radius:8px;background:rgba(223,74,86,.08);color:#ff9aa2;cursor:pointer;font-size:8px}
	@media(max-width:1260px){.workbench-grid{grid-template-columns:220px minmax(430px,1fr) 250px}.field-rail{padding-inline:11px}.map-node{width:154px}}
	@media(max-width:1080px){.fact-header{align-items:flex-start}.header-actions{flex-wrap:wrap;justify-content:flex-end}.workbench-grid{grid-template-columns:220px minmax(480px,1fr)}.fact-inspector{display:none}}
	@media(max-width:760px){.fact-workbench{grid-template-rows:auto 1fr}.fact-header{flex-direction:column}.header-actions{justify-content:flex-start}.workbench-grid{display:block}.field-rail{max-height:275px;border-right:0;border-bottom:1px solid var(--line)}.map-stage{min-height:650px}.map-status span:not(:first-child){display:none}}
</style>
