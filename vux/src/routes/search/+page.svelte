<script lang="ts">
	import { onMount } from 'svelte';
	import { loadApiFixtures } from '$lib/api/vapi';
	import DocumentView from '$lib/views/DocumentView.svelte';
	import TableView from '$lib/views/TableView.svelte';
	import XYView from '$lib/views/XYView.svelte';
	import { documentFixture, tableFixture, tramGraphFixture, xyFixture } from '$lib/views/fixtures';
	import type { TramGraphEdge, TramGraphNode, ViewKind } from '$lib/views/contracts';

	let nodes = $state<TramGraphNode[]>(tramGraphFixture.data.nodes);
	let edges = $state<TramGraphEdge[]>(tramGraphFixture.data.edges);
	let selectedId = $state(tramGraphFixture.data.nodes[0]?.id ?? '');
	let search = $state('');
	let showAdd = $state(false);
	let saved = $state(false);
	let viewMode = $state<ViewKind>('tram_graph');
	let apiStatus = $state<'loading' | 'live' | 'fallback'>('loading');
	let documentView = $state(documentFixture);
	let xyView = $state(xyFixture);
	let tableView = $state(tableFixture);
	let dragging: { id: string; offsetX: number; offsetY: number } | null = null;

	let selected = $derived(nodes.find((node) => node.id === selectedId) ?? nodes[0]);
	let filteredNodes = $derived(
		nodes.filter((node) => node.label.toLowerCase().includes(search.toLowerCase()))
	);

	onMount(async () => {
		try {
			const fixtures = await loadApiFixtures();
			nodes = fixtures.tramGraph.data.nodes;
			edges = fixtures.tramGraph.data.edges;
			documentView = fixtures.document;
			xyView = fixtures.xy;
			tableView = fixtures.table;
			selectedId = nodes[0]?.id ?? '';
			apiStatus = 'live';
		} catch (error) {
			console.warn('vapi unavailable; keeping local fixtures', error);
			apiStatus = 'fallback';
		}
	});

	function pointerDown(event: PointerEvent, node: TramGraphNode) {
		const target = event.currentTarget as HTMLElement;
		target.setPointerCapture(event.pointerId);
		const canvas = target.parentElement?.getBoundingClientRect();
		if (!canvas) return;
		dragging = {
			id: node.id,
			offsetX: event.clientX - canvas.left - (node.x / 100) * canvas.width,
			offsetY: event.clientY - canvas.top - (node.y / 100) * canvas.height
		};
	}

	function pointerMove(event: PointerEvent) {
		if (!dragging) return;
		const canvas = (event.currentTarget as HTMLElement).getBoundingClientRect();
		const node = nodes.find((item) => item.id === dragging?.id);
		if (!node) return;
		node.x = Math.max(8, Math.min(92, ((event.clientX - canvas.left - dragging.offsetX) / canvas.width) * 100));
		node.y = Math.max(10, Math.min(88, ((event.clientY - canvas.top - dragging.offsetY) / canvas.height) * 100));
	}

	function addNode() {
		const label = search.trim() || 'New tram';
		const id = `${label.toLowerCase().replace(/[^a-z0-9]+/g, '-')}-${nodes.length}`;
		nodes.push({ id, label, subtitle: 'Unresolved reference', x: 50, y: 50, components: [] });
		selectedId = id;
		search = '';
		showAdd = false;
	}
</script>

<svelte:head>
	<title>Search · vux</title>
	<meta name="description" content="Evidence-first tram research workspace" />
</svelte:head>

<div class="search-shell">
	<main class="workspace">
		<header class="toolbar">
			<div class="view-switcher" aria-label="Result view">
				<button class:active={viewMode === 'tram_graph'} onclick={() => (viewMode = 'tram_graph')} title="Tram graph">Network</button>
				<button class:active={viewMode === 'document'} onclick={() => (viewMode = 'document')}>Document</button>
				<button class:active={viewMode === 'xy'} onclick={() => (viewMode = 'xy')}>XY</button>
				<button class:active={viewMode === 'table'} onclick={() => (viewMode = 'table')}>Table</button>
			</div>
			<div class="api-state" class:live={apiStatus === 'live'} class:fallback={apiStatus === 'fallback'}>
				<span></span>{apiStatus === 'live' ? 'vapi live' : apiStatus === 'fallback' ? 'local fixtures' : 'connecting'}
			</div>
			<div class="search-wrap">
				<span>⌕</span>
				<input
					bind:value={search}
					onfocus={() => (showAdd = true)}
					aria-label="Search trams"
					placeholder="Search companies, people, documents…"
				/>
				{#if showAdd && search}
					<div class="search-popover">
						{#each filteredNodes as node}
							<button onclick={() => { selectedId = node.id; showAdd = false; search = ''; }}>
								<span class="mini-dot"></span><span><b>{node.label}</b><small>{node.subtitle}</small></span>
							</button>
						{/each}
						<button class="add-result" onclick={addNode}>＋ Add "{search}" to canvas</button>
					</div>
				{/if}
			</div>
			<button class="tool-button">Filters <span class="badge">3</span></button>
			<button class="tool-button">Expand</button>
			<button class:confirmed={saved} class="save-button" onclick={() => (saved = !saved)}>
				{saved ? 'Saved' : 'Save view'}
			</button>
		</header>

		{#if viewMode === 'tram_graph'}
			<section
				class="canvas"
				aria-label="Tram relationship canvas"
				onpointermove={pointerMove}
				onpointerup={() => (dragging = null)}
				onpointercancel={() => (dragging = null)}
			>
				<div class="canvas-caption"><span class="live-dot"></span> Material relationships · last 3 years</div>
				<svg class="edges" aria-hidden="true">
					{#each edges as edge}
						{@const from = nodes.find((item) => item.id === edge.from)}
						{@const to = nodes.find((item) => item.id === edge.to)}
						{#if from && to}
							<line x1={`${from.x}%`} y1={`${from.y}%`} x2={`${to.x}%`} y2={`${to.y}%`} />
							<text x={`${(from.x + to.x) / 2}%`} y={`${(from.y + to.y) / 2}%`}>{edge.relation} · {edge.evidenceCount}</text>
						{/if}
					{/each}
				</svg>

				{#each nodes as node}
					<button
						class="entity"
						class:selected={selectedId === node.id}
						style={`left:${node.x}%;top:${node.y}%`}
						onpointerdown={(event) => pointerDown(event, node)}
						onclick={() => (selectedId = node.id)}
						aria-label={`Select ${node.label}`}
					>
						<span class="entity-icon">{node.label.charAt(0).toUpperCase()}</span>
						<b>{node.label}</b>
						<small>{node.components[0]?.label ?? 'Unresolved'}</small>
						<span class="handle" aria-hidden="true"></span>
					</button>
				{/each}

				<div class="canvas-help">Drag trams to arrange · click to inspect</div>
			</section>
		{:else if viewMode === 'document'}
			<DocumentView view={documentView} />
		{:else if viewMode === 'xy'}
			<XYView view={xyView} />
		{:else}
			<TableView view={tableView} />
		{/if}
	</main>

	{#if selected}
		<aside class="inspector">
			<div class="inspector-top">
				<span class="eyebrow">Selected tram</span>
				<button aria-label="More options">•••</button>
			</div>
			<h1>{selected.label}</h1>
			<p class="subtitle">{selected.subtitle}</p>
			<div class="trust"><span>Evidence coverage</span><b>Strong · 91%</b><i><span></span></i></div>

			<div class="tab-row"><button class="active">Overview</button><button>Facts</button><button>Documents</button></div>

			<section class="metric-grid">
				<div><span>Components</span><b>{selected.components.length}</b><small>Attached to this tram</small></div>
				<div>
					<span>Connections</span>
					<b>{edges.filter((edge) => edge.from === selected.id || edge.to === selected.id).length}</b>
					<small>Material only</small>
				</div>
			</section>

			{#if selected.components.length}
				<section class="component-tags">
					{#each selected.components as component}
						<span class="component-tag">{component.label}</span>
					{/each}
				</section>
			{/if}

			<section class="signal">
				<div><span class="signal-mark">⌁</span><b>Forensic attention</b></div>
				<strong>Moderate</strong>
				<p>Receivables increased faster than reported revenue across two periods.</p>
				<button>Review 3 contributors →</button>
			</section>

			<section class="findings">
				<div class="section-heading"><b>Recent evidence</b><button>View all</button></div>
				<article><span class="doc-icon">D</span><div><b>2026 Proxy Statement</b><p>Executive compensation table updated</p><small>DEF 14A · 4 days ago</small></div></article>
				<article><span class="doc-icon">D</span><div><b>Supplier disclosure</b><p>Names US Dairy as material supplier</p><small>Press release · 12 days ago</small></div></article>
				<article><span class="doc-icon">D</span><div><b>Quarterly report</b><p>Working capital discussion changed</p><small>10-Q · 19 days ago</small></div></article>
			</section>
		</aside>
	{/if}
</div>
