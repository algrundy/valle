<script lang="ts">
	import { onMount } from 'svelte';
	import StudioHeader from './StudioHeader.svelte';
	import GraphCanvas from './GraphCanvas.svelte';
	import {
		seeds,
		seedEdges,
		neighbors,
		searchEntities,
		glyphs,
		transfers,
		type Entity,
		type Edge
	} from './model';
	import './studio.css';
	function revealEvidence(node: HTMLElement) {
		node.scrollIntoView({ behavior: 'smooth', block: 'start' });
	}
	let nodes = $state<Entity[]>(seeds.map((n) => ({ ...n })));
	let edges = $state<Edge[]>(seedEdges.map((e) => ({ ...e })));
	let navigation = $state<string[]>([]);
	let selectedId = $state('yzy');
	let query = $state('');
	let executedQuery = $state('');
	let mode = $state<'search' | 'tantivy'>('search');
	let executedMode = $state<'search' | 'tantivy'>('search');
	let kind = $state('all');
	let error = $state('');
	let status = $state('');
	let loadingId = $state('');
	let cursors = $state<Record<string, number | null>>({});
	let view = $state<'map' | 'table'>('map');
	let tab = $state<'overview' | 'facts' | 'sources'>('overview');
	let provenance = $state(false);
	let sourceIndex = $state(0);
	let tablePage = $state(1);
	let saved = $state(false);
	let hasSaved = $state(false);
	const KEY = 'vux.investigation.view.v1';
	let selected = $derived(nodes.find((n) => n.id === selectedId) ?? nodes[0]);
	let results = $derived.by(() => {
		try {
			return searchEntities(executedQuery, executedMode, nodes).filter(
				(n) => kind === 'all' || n.kind === kind
			);
		} catch {
			return [];
		}
	});
	let connected = $derived(edges.filter((e) => e.from === selectedId || e.to === selectedId));
	let row = $derived(transfers[sourceIndex]);
	onMount(() => {
		try {
			hasSaved = !!localStorage.getItem(KEY);
		} catch {
			/* Saving will show a useful error. */
		}
	});
	function run() {
		try {
			searchEntities(query, mode, nodes);
			executedQuery = query;
			executedMode = mode;
			error = '';
			tablePage = 1;
			saved = false;
			status = 'Query applied to the loaded sample. Expand an entity to discover more.';
		} catch (e) {
			error = (e as Error).message;
		}
	}
	function select(id: string) {
		if (id !== selectedId) navigation = [...navigation, selectedId];
		selectedId = id;
		tab = 'overview';
		provenance = false;
	}
	function back() {
		const id = navigation.pop();
		if (id) {
			selectedId = id;
			tab = 'overview';
			provenance = false;
		}
	}
	function collapse() {
		tablePage = 1;
		const prefix = selectedId + '/';
		nodes = nodes.filter((n) => !n.id.startsWith(prefix));
		edges = edges.filter((e) => !e.from.startsWith(prefix) && !e.to.startsWith(prefix));
		navigation = navigation.filter((id) => !id.startsWith(prefix));
		cursors = Object.fromEntries(Object.entries(cursors).filter(([id]) => !id.startsWith(prefix)));
		cursors[selectedId] = 0;
		status = 'Collapsed the loaded branch. You can expand it again at any time.';
		saved = false;
	}
	async function expand() {
		const parent = selected;
		if (!parent || loadingId || cursors[parent.id] === null) return;
		if (nodes.length >= 60) {
			status = 'Working set is limited to 60 nodes. Collapse a loaded branch to make room.';
			return;
		}
		loadingId = parent.id;
		status = '';
		try {
			const page = await neighbors(parent, cursors[parent.id] ?? 0, Math.min(3, 60 - nodes.length));
			nodes = [...nodes, ...page.nodes.filter((n) => !nodes.some((old) => old.id === n.id))];
			edges = [...edges, ...page.edges.filter((e) => !edges.some((old) => old.id === e.id))];
			cursors[parent.id] = page.next;
			status = `Loaded ${page.nodes.length} relationships for ${parent.label}. ${page.next === null ? 'All sample relationships loaded.' : 'More available.'}`;
			saved = false;
		} catch {
			status = 'Relationships could not be loaded. Try again.';
		} finally {
			loadingId = '';
		}
	}
	function reset() {
		navigation = [];
		nodes = seeds.map((n) => ({ ...n }));
		edges = seedEdges.map((e) => ({ ...e }));
		cursors = {};
		selectedId = 'yzy';
		query = '';
		executedQuery = '';
		kind = 'all';
		error = '';
		provenance = false;
		tablePage = 1;
		status = 'Returned to the six starting entities.';
		saved = false;
	}
	function save() {
		try {
			localStorage.setItem(
				KEY,
				JSON.stringify({
					nodes,
					edges,
					cursors,
					selectedId,
					query: executedQuery,
					mode: executedMode,
					kind
				})
			);
			saved = true;
			hasSaved = true;
			status = 'View saved in this browser, including node positions and expanded branches.';
		} catch {
			status = 'Could not save this view. Browser storage may be full or unavailable.';
		}
	}
	function restore() {
		tablePage = 1;
		try {
			const data = JSON.parse(localStorage.getItem(KEY) ?? 'null');
			if (
				!data ||
				!Array.isArray(data.nodes) ||
				data.nodes.length > 60 ||
				!data.nodes.every(
					(n: Entity) =>
						typeof n.id === 'string' &&
						typeof n.label === 'string' &&
						typeof n.detail === 'string' &&
						Number.isFinite(n.x) &&
						Number.isFinite(n.y) &&
						n.kind in glyphs
				) ||
				!Array.isArray(data.edges) ||
				!data.edges.every(
					(e: Edge) =>
						typeof e.id === 'string' &&
						typeof e.from === 'string' &&
						typeof e.to === 'string' &&
						typeof e.label === 'string'
				)
			)
				throw new Error();
			navigation = [];
			nodes = data.nodes;
			edges = data.edges;
			cursors = data.cursors ?? {};
			selectedId = data.selectedId;
			query = data.query;
			executedQuery = data.query;
			mode = data.mode;
			executedMode = data.mode;
			kind = data.kind;
			error = '';
			saved = true;
			status = 'Saved view restored.';
		} catch {
			status = 'This saved view could not be restored. Start a new view instead.';
		}
	}
</script>

<svelte:head><title>Explore relationships · vux</title></svelte:head>
<main class="studio">
	<StudioHeader
		section="Explore"
		title="Follow the evidence."
		subtitle="A spatial workspace for questions, connections, and the sources behind them."
	/>
	<section class="query-panel" aria-label="Query workspace">
		<form
			onsubmit={(e) => {
				e.preventDefault();
				run();
			}}
		>
			<div class="tabs" aria-label="Query mode">
				<button
					type="button"
					class:active={mode === 'search'}
					aria-pressed={mode === 'search'}
					onclick={() => (mode = 'search')}>Search</button
				><button
					type="button"
					class:active={mode === 'tantivy'}
					aria-pressed={mode === 'tantivy'}
					onclick={() => (mode = 'tantivy')}>Tantivy</button
				>
			</div>
			<div class="query-input">
				<span>⌕</span><input
					aria-label="Search or query entities"
					bind:value={query}
					placeholder={mode === 'search'
						? 'Search entities, wallets, documents…'
						: 'kind:wallet AND label:"Sample"'}
				/>
			</div>
			<button class="primary" type="submit">Run query ↵</button>
		</form>
		<div class="query-meta">
			<span
				>{mode === 'tantivy'
					? 'Syntax preview · kind:, label:, quoted phrases, AND / OR / NOT. Full Tantivy requires the backend.'
					: 'Search this working set, then expand relationships to go deeper.'}</span
			><span>Sample dataset · no live queries</span>
		</div>
		{#if error}<p class="notice error" role="alert">{error}</p>{/if}
	</section>
	<div class="results-toolbar">
		<div class="tabs">
			<button
				class:active={view === 'map'}
				aria-pressed={view === 'map'}
				onclick={() => (view = 'map')}>◈ Map</button
			><button
				class:active={view === 'table'}
				aria-pressed={view === 'table'}
				onclick={() => (view = 'table')}>☷ Table</button
			>
		</div>
		<span class="result-count">{results.length} entities <span>/ {nodes.length} loaded</span></span
		><select aria-label="Filter entity type" bind:value={kind} onchange={() => (tablePage = 1)}
			><option value="all">All types</option
			>{#each ['token', 'wallet', 'document', 'pool'] as k}<option value={k}
					>{k[0].toUpperCase() + k.slice(1)}</option
				>{/each}</select
		><span class="spacer"></span>{#if hasSaved}<button onclick={restore}>Restore view</button
			>{/if}<button onclick={save}>{saved ? '✓ Saved' : 'Save view'}</button><button
			onclick={reset}
			disabled={!!loadingId}>Reset</button
		>
	</div>
	<div class="explore-layout">
		<section class="results-area" aria-label="Query results">
			{#if view === 'map'}<GraphCanvas
					nodes={results}
					{edges}
					{selectedId}
					onselect={select}
					onmove={(id, x, y) => {
						const n = nodes.find((n) => n.id === id);
						if (n) {
							n.x = x;
							n.y = y;
							saved = false;
						}
					}}
				/>
			{:else}<div class="entity-table">
					<div class="table-scroll">
						<table>
							<thead
								><tr><th>Entity</th><th>Type</th><th>Facts</th><th>Relationships</th><th></th></tr
								></thead
							><tbody
								>{#each results.slice((tablePage - 1) * 10, tablePage * 10) as n}<tr
										><td>{glyphs[n.kind]} &nbsp; {n.label}</td><td>{n.kind}</td><td>{n.facts}</td
										><td>{n.connections}</td><td
											><button onclick={() => select(n.id)}>Inspect →</button></td
										></tr
									>{/each}</tbody
							>
						</table>
					</div>
					{#if !results.length}<div class="empty-state">
							<b>No matches</b>
							<p>Clear the type filter or try another query.</p>
						</div>{/if}
					<div class="bottom-bar">
						<span class="note"
							>Page {tablePage} of {Math.max(1, Math.ceil(results.length / 10))}</span
						>
						<div class="actions">
							<button disabled={tablePage === 1} onclick={() => tablePage--}>Previous</button
							><button disabled={tablePage * 10 >= results.length} onclick={() => tablePage++}
								>Next</button
							>
						</div>
					</div>
				</div>{/if}
			<footer class="map-status" role="status">
				{status || 'Load relationships on demand · 3 at a time · 60-node working limit'}<span
					>SYNTHETIC DATA</span
				>
			</footer>
		</section>
		<aside class="result-inspector" aria-label="Selected entity">
			{#if selected}<div class="inspector-eyebrow">
					{#if navigation.length}<button class="link-button" onclick={back}>← Back</button
						>{/if}<span class="studio-eyebrow">SELECTED {selected.kind}</span><span
						class="entity-type">{glyphs[selected.kind]}</span
					>
				</div>
				<h2>{selected.label}</h2>
				<p class="muted small">{selected.detail}</p>
				<div class="inspector-tabs" role="group" aria-label="Entity details">
					{#each ['overview', 'facts', 'sources'] as t}<button
							class:active={tab === t}
							aria-pressed={tab === t}
							onclick={() => (tab = t as typeof tab)}>{t[0].toUpperCase() + t.slice(1)}</button
						>{/each}
				</div>
				{#if tab === 'overview'}<div class="inspector-stats">
						<div><span>Evidence facts</span><strong>{selected.facts}</strong></div>
						<div><span>Loaded links</span><strong>{connected.length}</strong></div>
					</div>
					<div class="research-note">
						<span>◇ Working question</span>
						<p>What activity preceded the first observed transfer?</p>
						<small>Explore relationships to gather context. Wallet ownership is unverified.</small>
					</div>
					<div class="section-title">
						<h3>Connections</h3>
						<span>{connected.length}</span>
					</div>
					{#each connected.slice(0, 5) as edge}{@const other = nodes.find(
							(n) => n.id === (edge.from === selectedId ? edge.to : edge.from)
						)}{#if other}<button class="connection" onclick={() => select(other.id)}
								><span>{glyphs[other.kind]}</span>
								<div><b>{other.label}</b><small>{edge.label}</small></div>
								<span>↗</span></button
							>{/if}{/each}
				{:else if tab === 'facts'}<p class="note">
						Illustrative assertions attached to this entity.
					</p>
					{#each ['Appears in launch sample', 'Connected by a sample transfer', 'Ownership remains unattributed'] as fact, i}<button
							class="fact-result"
							onclick={() => {
								sourceIndex = i;
								provenance = true;
							}}
							><span class="tag">{i === 2 ? 'Research note' : 'Evidence'}</span><b>{fact}</b><small
								>Inspect provenance →</small
							></button
						>{/each}
				{:else}<p class="note">Sources in this synthetic investigation.</p>
					{#each ['Launch transfers.csv', 'Research notes'] as doc, i}<button
							class="connection"
							onclick={() => {
								sourceIndex = i;
								provenance = true;
							}}
							><span>▤</span>
							<div><b>{doc}</b><small>Sample evidence · open provenance</small></div></button
						>{/each}<a class="button-link" href="/upload">Add a source ↗</a>{/if}
				<div class="inspector-bottom">
					{#if nodes.some((n) => n.id.startsWith(selectedId + '/'))}<button
							onclick={collapse}
							disabled={!!loadingId}>Collapse loaded branch</button
						>{/if}<button
						class="primary"
						onclick={expand}
						disabled={!!loadingId || cursors[selected.id] === null || nodes.length >= 60}
						>{loadingId === selected.id
							? 'Loading relationships…'
							: cursors[selected.id] === null
								? 'All relationships loaded'
								: '＋ Load 3 relationships'}</button
					><button onclick={() => (provenance = !provenance)}
						>{provenance ? 'Close provenance' : '⌁ Inspect provenance'}</button
					>
				</div>{/if}
		</aside>
	</div>
	{#if provenance}<section
			class="provenance-panel"
			aria-label="Provenance viewer"
			use:revealEvidence
		>
			<header>
				<div>
					<span class="studio-eyebrow">EVIDENCE TRAIL / {selected?.label}</span>
					<h2>Trace the assertion to its source.</h2>
				</div>
				<button onclick={() => (provenance = false)} aria-label="Close provenance">✕</button>
			</header>
			<div class="provenance-content">
				<div class="trail">
					<div>
						<span>01</span>
						<p><b>Source document</b><small>Launch transfers.csv · synthetic fixture</small></p>
					</div>
					<i>↓</i>
					<div>
						<span>02</span>
						<p><b>Extraction</b><small>CSV field map · version 1 · demo run</small></p>
					</div>
					<i>↓</i>
					<div>
						<span>03</span>
						<p>
							<b>Evidence assertion</b><small>Sample transfer · source row {sourceIndex + 1}</small>
						</p>
					</div>
				</div>
				<div class="source-excerpt">
					<div class="section-title">
						<span class="tag">SOURCE ROW {sourceIndex + 1}</span>
						<div class="actions">
							<button
								aria-label="Previous evidence row"
								disabled={sourceIndex === 0}
								onclick={() => sourceIndex--}>←</button
							><button
								aria-label="Next evidence row"
								disabled={sourceIndex === transfers.length - 1}
								onclick={() => sourceIndex++}>→</button
							>
						</div>
					</div>
					<dl>
						{#each Object.entries(row).filter(([key]) => key !== 'id') as [key, value]}<div>
								<dt>{key}</dt>
								<dd>{value}</dd>
							</div>{/each}
					</dl>
					<p class="note">
						Illustrative lineage only. This sample has no verified chain transaction or
						cryptographic receipt.
					</p>
				</div>
			</div>
		</section>{/if}
</main>

<style>
	.query-panel {
		padding: 18px 24px 12px;
		border-bottom: 1px solid var(--line);
		background: var(--black-raised);
	}
	form {
		display: flex;
		gap: 10px;
		align-items: center;
	}
	.query-input {
		position: relative;
		flex: 1;
	}
	.query-input span {
		position: absolute;
		left: 12px;
		top: 8px;
		font-size: 21px;
		color: var(--muted);
	}
	.query-input input {
		width: 100%;
		height: 41px;
		padding-left: 38px;
	}
	.query-meta {
		display: flex;
		justify-content: space-between;
		gap: 20px;
		margin-top: 10px;
		font-size: 10px;
		color: var(--muted-low);
	}
	.results-toolbar {
		display: flex;
		gap: 12px;
		align-items: center;
		padding: 10px 20px;
		border-bottom: 1px solid var(--line);
		flex-wrap: wrap;
	}
	.results-toolbar > button,
	.results-toolbar select {
		min-height: 30px;
		padding: 6px 9px;
		font-size: 11px;
	}
	.result-count {
		font-size: 11px;
		color: var(--text-soft);
	}
	.result-count span {
		color: var(--muted-low);
	}
	.explore-layout {
		display: grid;
		grid-template-columns: minmax(0, 1fr) 295px;
	}
	.results-area {
		min-width: 0;
	}
	.result-inspector {
		border-left: 1px solid var(--line);
		background: var(--black-raised);
		padding: 23px 20px;
		max-height: 850px;
		overflow: auto;
	}
	.inspector-eyebrow {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	.entity-type {
		color: #92afe2;
		font-size: 22px;
	}
	.result-inspector h2 {
		font-size: 25px;
		margin-top: 12px;
	}
	.inspector-tabs {
		display: flex;
		gap: 10px;
		border-bottom: 1px solid var(--line);
		margin: 24px 0 20px;
	}
	.inspector-tabs button {
		border: 0;
		background: none;
		border-radius: 0;
		padding: 0 0 11px;
		min-height: 30px;
		color: var(--muted);
	}
	.inspector-tabs button.active {
		color: var(--text);
		border-bottom: 2px solid var(--neon-indigo);
	}
	.inspector-stats {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 10px;
	}
	.inspector-stats div {
		border: 1px solid var(--line);
		border-radius: 7px;
		padding: 13px;
	}
	.inspector-stats span {
		display: block;
		color: var(--muted);
		font-size: 10px;
	}
	.inspector-stats strong {
		display: block;
		font:
			26px Georgia,
			serif;
		margin-top: 8px;
	}
	.research-note {
		margin: 20px 0;
		padding: 15px;
		border: 1px solid #5a4030;
		border-radius: 8px;
		background: linear-gradient(120deg, #251c15, #16151a);
	}
	.research-note > span {
		font-size: 11px;
		color: #edb57e;
	}
	.research-note p {
		font-size: 12px;
		line-height: 1.5;
	}
	.research-note small {
		font-size: 10px;
		line-height: 1.6;
		color: #b59c87;
		display: block;
	}
	.section-title {
		display: flex;
		justify-content: space-between;
		align-items: center;
		margin: 15px 0 7px;
	}
	.section-title h3 {
		margin: 0;
	}
	.section-title > span {
		font-size: 10px;
		color: var(--muted);
	}
	.studio .connection {
		display: flex;
		width: 100%;
		text-align: left;
		justify-content: flex-start;
		border: 0;
		border-bottom: 1px solid var(--line);
		border-radius: 0;
		background: none;
		padding: 13px 0;
	}
	.connection > span:first-child {
		display: grid;
		place-items: center;
		width: 29px;
		height: 31px;
		border: 1px solid var(--line-strong);
		border-radius: 6px;
		color: #a2b9da;
	}
	.connection div {
		flex: 1;
		min-width: 0;
	}
	.connection b {
		display: block;
		font-size: 11px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-weight: 500;
	}
	.connection small {
		display: block;
		color: var(--muted);
		font-size: 10px;
		margin-top: 4px;
	}
	.inspector-bottom {
		display: flex;
		flex-direction: column;
		gap: 8px;
		margin-top: 25px;
	}
	.entity-table {
		padding: 25px;
		min-height: 580px;
	}
	.map-status {
		display: flex;
		justify-content: space-between;
		gap: 15px;
		align-items: center;
		min-height: 42px;
		border-top: 1px solid var(--line);
		padding: 10px 18px;
		color: var(--muted);
		font-size: 10px;
	}
	.map-status span {
		font-size: 8px;
		letter-spacing: 0.1em;
		white-space: nowrap;
		color: #c5996a;
	}
	.studio .fact-result {
		display: flex;
		align-items: flex-start;
		flex-direction: column;
		width: 100%;
		text-align: left;
		margin: 9px 0;
		padding: 14px;
		gap: 10px;
	}
	.fact-result b {
		font-weight: 500;
		font-size: 12px;
	}
	.fact-result small {
		color: #a3b1ff;
		font-size: 10px;
	}
	.provenance-panel {
		border-top: 1px solid #425784;
		background: linear-gradient(110deg, #111b2c, #090f17);
		padding: 24px 30px;
	}
	.provenance-panel header {
		display: flex;
		justify-content: space-between;
		align-items: center;
	}
	.provenance-content {
		display: grid;
		grid-template-columns: 1fr 1.4fr;
		gap: 35px;
	}
	.trail {
		padding: 12px 0;
	}
	.trail > div {
		display: flex;
		align-items: center;
		gap: 13px;
	}
	.trail > div > span {
		padding: 9px;
		border: 1px solid #334d67;
		border-radius: 8px;
		font: 11px monospace;
		color: #99b9e2;
	}
	.trail p {
		margin: 0;
	}
	.trail b {
		display: block;
		font-size: 12px;
	}
	.trail small {
		display: block;
		font-size: 10px;
		color: var(--muted);
		margin-top: 5px;
	}
	.trail i {
		display: block;
		margin: 12px 0 12px 16px;
		font-style: normal;
		color: #496b8e;
	}
	.source-excerpt {
		border: 1px solid var(--line-strong);
		border-radius: 8px;
		padding: 8px 18px;
		background: #060c14;
	}
	.source-excerpt dl {
		font: 11px monospace;
	}
	.source-excerpt dl div {
		display: grid;
		grid-template-columns: 95px 1fr;
		gap: 10px;
		padding: 6px 0;
	}
	.source-excerpt dt {
		color: var(--muted);
	}
	.source-excerpt dd {
		margin: 0;
		overflow-wrap: anywhere;
		color: #b8cee0;
	}
	@media (max-width: 1150px) {
		.explore-layout {
			grid-template-columns: minmax(0, 1fr) 265px;
		}
		.result-inspector {
			padding: 20px 15px;
		}
		.query-meta > span:last-child {
			display: none;
		}
	}
	@media (max-width: 850px) {
		.explore-layout {
			grid-template-columns: 1fr;
		}
		.result-inspector {
			border-left: 0;
			border-top: 1px solid var(--line);
			max-height: none;
		}
		.query-panel {
			padding: 15px;
		}
		.query-panel form {
			flex-wrap: wrap;
		}
		.query-input {
			min-width: 170px;
		}
		.provenance-content {
			grid-template-columns: 1fr;
		}
		.provenance-panel {
			padding: 20px;
		}
		.results-toolbar {
			padding: 10px;
		}
		.query-meta {
			line-height: 1.5;
		}
		.entity-table {
			padding: 15px;
			min-height: 400px;
		}
	}
</style>
