<script lang="ts">
	import { onMount } from 'svelte';
	import { loadApiFixtures } from '$lib/api/vapi';
	import DocumentView from '$lib/views/DocumentView.svelte';
	import TableView from '$lib/views/TableView.svelte';
	import XYView from '$lib/views/XYView.svelte';
	import { documentFixture, tableFixture, xyFixture } from '$lib/views/fixtures';
	import type { ViewKind } from '$lib/views/contracts';

	type EntityKind = 'organization' | 'person' | 'document' | 'source';
	type Entity = {
		id: string;
		name: string;
		kind: EntityKind;
		x: number;
		y: number;
		facts: number;
		subtitle: string;
	};

	type Link = { from: string; to: string; label: string; evidence: number };

	let entities = $state<Entity[]>([
		{ id: 'whole-foods', name: 'Whole Foods', kind: 'organization', x: 48, y: 43, facts: 291, subtitle: 'Retailer · Amazon subsidiary' },
		{ id: 'us-dairy', name: 'US Dairy', kind: 'organization', x: 73, y: 23, facts: 112, subtitle: 'Food producer' },
		{ id: 'organic-milk', name: 'Organic Milk', kind: 'organization', x: 20, y: 20, facts: 34, subtitle: 'Product organization' },
		{ id: 'mara-vale', name: 'Mara Vale', kind: 'person', x: 76, y: 70, facts: 47, subtitle: 'Officer · Director' },
		{ id: 'def14a', name: '2026 Proxy', kind: 'document', x: 24, y: 72, facts: 18, subtitle: 'DEF 14A · 4 days ago' }
	]);

	let links = $state<Link[]>([
		{ from: 'organic-milk', to: 'us-dairy', label: 'supplied by', evidence: 6 },
		{ from: 'us-dairy', to: 'whole-foods', label: 'supplies', evidence: 11 },
		{ from: 'whole-foods', to: 'mara-vale', label: 'officer', evidence: 8 },
		{ from: 'whole-foods', to: 'def14a', label: 'disclosed in', evidence: 18 }
	]);

	let selectedId = $state('whole-foods');
	let search = $state('');
	let showAdd = $state(false);
	let saved = $state(false);
	let viewMode = $state<ViewKind>('entity_graph');
	let apiStatus = $state<'loading' | 'live' | 'fallback'>('loading');
	let documentView = $state(documentFixture);
	let xyView = $state(xyFixture);
	let tableView = $state(tableFixture);
	let dragging: { id: string; offsetX: number; offsetY: number } | null = null;

	let selected = $derived(entities.find((entity) => entity.id === selectedId) ?? entities[0]);
	let filteredEntities = $derived(
		entities.filter((entity) => entity.name.toLowerCase().includes(search.toLowerCase()))
	);

	onMount(async () => {
		try {
			const fixtures = await loadApiFixtures();
			entities = fixtures.entities;
			links = fixtures.links;
			documentView = fixtures.document;
			xyView = fixtures.xy;
			tableView = fixtures.table;
			selectedId = entities[0]?.id ?? '';
			apiStatus = 'live';
		} catch (error) {
			console.warn('vapi unavailable; keeping local fixtures', error);
			apiStatus = 'fallback';
		}
	});

	const kindLabel: Record<EntityKind, string> = {
		organization: 'Organization',
		person: 'Person',
		document: 'Document',
		source: 'Source'
	};

	function pointerDown(event: PointerEvent, entity: Entity) {
		const target = event.currentTarget as HTMLElement;
		target.setPointerCapture(event.pointerId);
		const canvas = target.parentElement?.getBoundingClientRect();
		if (!canvas) return;
		dragging = {
			id: entity.id,
			offsetX: event.clientX - canvas.left - (entity.x / 100) * canvas.width,
			offsetY: event.clientY - canvas.top - (entity.y / 100) * canvas.height
		};
	}

	function pointerMove(event: PointerEvent) {
		if (!dragging) return;
		const canvas = (event.currentTarget as HTMLElement).getBoundingClientRect();
		const entity = entities.find((item) => item.id === dragging?.id);
		if (!entity) return;
		entity.x = Math.max(8, Math.min(92, ((event.clientX - canvas.left - dragging.offsetX) / canvas.width) * 100));
		entity.y = Math.max(10, Math.min(88, ((event.clientY - canvas.top - dragging.offsetY) / canvas.height) * 100));
	}

	function addEntity() {
		const name = search.trim() || 'New organization';
		const id = `${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}-${entities.length}`;
		entities.push({ id, name, kind: 'organization', x: 50, y: 50, facts: 0, subtitle: 'Unresolved entity' });
		selectedId = id;
		search = '';
		showAdd = false;
	}
</script>

<svelte:head>
	<title>Vux · Virgil entity workbench</title>
	<meta name="description" content="Evidence-first entity research workspace" />
</svelte:head>

<div class="app-shell">
	<aside class="sidebar">
		<div class="brand"><span class="brand-mark">V</span><span>vux</span></div>
		<nav aria-label="Primary navigation">
			<p class="nav-label">Workspace</p>
			<button class="nav-item active"><span>◉</span> Entity canvas</button>
			<button class="nav-item"><span>◇</span> Facts <em>1,284</em></button>
			<button class="nav-item"><span>▤</span> Documents <em>93</em></button>
			<button class="nav-item"><span>↻</span> Runs</button>
		</nav>

		<div class="templates">
			<p class="nav-label">Saved views</p>
			<button class="template"><b>Supply chain</b><span>3 entities · 2 links</span></button>
			<button class="template"><b>Board overlap</b><span>6 entities · 11 links</span></button>
			<button class="template"><b>Forensic watch</b><span>8 entities · 4 signals</span></button>
		</div>

		<div class="profile"><span class="avatar">AS</span><span><b>Alex</b><small>System workspace</small></span></div>
	</aside>

	<main class="workspace">
		<header class="toolbar">
			<div class="view-switcher" aria-label="Result view">
				<button class:active={viewMode === 'entity_graph'} onclick={() => viewMode = 'entity_graph'} title="Entity graph">Network</button>
				<button class:active={viewMode === 'document'} onclick={() => viewMode = 'document'}>Document</button>
				<button class:active={viewMode === 'xy'} onclick={() => viewMode = 'xy'}>XY</button>
				<button class:active={viewMode === 'table'} onclick={() => viewMode = 'table'}>Table</button>
			</div>
			<div class="api-state" class:live={apiStatus === 'live'} class:fallback={apiStatus === 'fallback'}>
				<span></span>{apiStatus === 'live' ? 'vapi live' : apiStatus === 'fallback' ? 'local fixtures' : 'connecting'}
			</div>
			<div class="search-wrap">
				<span>⌕</span>
				<input bind:value={search} onfocus={() => showAdd = true} aria-label="Search entities" placeholder="Search companies, people, documents…" />
				{#if showAdd && search}
					<div class="search-popover">
						{#each filteredEntities as entity}
							<button onclick={() => { selectedId = entity.id; showAdd = false; search = ''; }}>
								<span class="mini-dot {entity.kind}"></span><span><b>{entity.name}</b><small>{entity.subtitle}</small></span>
							</button>
						{/each}
						<button class="add-result" onclick={addEntity}>＋ Add “{search}” to canvas</button>
					</div>
				{/if}
			</div>
			<button class="tool-button">Filters <span class="badge">3</span></button>
			<button class="tool-button">Expand</button>
			<button class:confirmed={saved} class="save-button" onclick={() => saved = !saved}>{saved ? 'Saved' : 'Save view'}</button>
		</header>

		{#if viewMode === 'entity_graph'}
		<section class="canvas" aria-label="Entity relationship canvas" onpointermove={pointerMove} onpointerup={() => dragging = null} onpointercancel={() => dragging = null}>
			<div class="canvas-caption"><span class="live-dot"></span> Material relationships · last 3 years</div>
			<svg class="edges" aria-hidden="true">
				{#each links as link}
					{@const from = entities.find((item) => item.id === link.from)}
					{@const to = entities.find((item) => item.id === link.to)}
					{#if from && to}
						<line x1={`${from.x}%`} y1={`${from.y}%`} x2={`${to.x}%`} y2={`${to.y}%`} />
						<text x={`${(from.x + to.x) / 2}%`} y={`${(from.y + to.y) / 2}%`}>{link.label} · {link.evidence}</text>
					{/if}
				{/each}
			</svg>

			{#each entities as entity}
				<button
					class="entity {entity.kind}"
					class:selected={selectedId === entity.id}
					style={`left:${entity.x}%;top:${entity.y}%`}
					onpointerdown={(event) => pointerDown(event, entity)}
					onclick={() => selectedId = entity.id}
					aria-label={`Select ${entity.name}`}
				>
					<span class="entity-icon">{entity.kind === 'person' ? 'P' : entity.kind === 'document' ? 'D' : entity.kind === 'source' ? 'S' : 'O'}</span>
					<b>{entity.name}</b>
					<small>{kindLabel[entity.kind]}</small>
					<span class="handle" aria-hidden="true"></span>
				</button>
			{/each}

			<div class="canvas-help">Drag entities to arrange · click to inspect</div>
		</section>
		{:else if viewMode === 'document'}
			<DocumentView view={documentView} />
		{:else if viewMode === 'xy'}
			<XYView view={xyView} />
		{:else}
			<TableView view={tableView} />
		{/if}
	</main>

	<aside class="inspector">
		<div class="inspector-top">
			<span class="eyebrow">Selected {selected.kind}</span>
			<button aria-label="More options">•••</button>
		</div>
		<h1>{selected.name}</h1>
		<p class="subtitle">{selected.subtitle}</p>
		<div class="trust"><span>Evidence coverage</span><b>Strong · 91%</b><i><span></span></i></div>

		<div class="tab-row"><button class="active">Overview</button><button>Facts</button><button>Documents</button></div>

		<section class="metric-grid">
			<div><span>Evidence facts</span><b>{selected.facts}</b><small>+18 this quarter</small></div>
			<div><span>Connections</span><b>{links.filter((link) => link.from === selected.id || link.to === selected.id).length}</b><small>Material only</small></div>
		</section>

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
</div>
