<script lang="ts">
	import { page } from '$app/state';
	import { loadSystemGraph, validateSystem } from '$lib/api/build';
	import type { BuildNode, SystemGraph } from '$lib/build/contracts';

	let worldId = $derived(page.params.world ?? '');
	let graph = $state<SystemGraph | null>(null);
	let apiStatus = $state<'loading' | 'live' | 'fallback'>('loading');
	let selectedNodeId = $state<string | null>(null);
	// No node-drag/persist yet, so "Arrange branches" is the one real lever
	// on layout: it flips ordering within each layer of the auto-layout.
	let reversed = $state(false);
	let validation = $state<{ checking: boolean; message: string | null; ok: boolean | null }>({
		checking: false,
		message: null,
		ok: null
	});

	$effect(() => {
		loadGraph(worldId);
	});

	async function loadGraph(id: string) {
		if (!id) return;
		apiStatus = 'loading';
		selectedNodeId = null;
		validation = { checking: false, message: null, ok: null };
		try {
			const result = await loadSystemGraph(id);
			graph = result.graph;
			apiStatus = result.live ? 'live' : 'fallback';
		} catch (error) {
			console.warn(`no graph available for "${id}"`, error);
			graph = null;
			apiStatus = 'fallback';
		}
	}

	async function runValidate() {
		validation = { checking: true, message: null, ok: null };
		const result = await validateSystem(worldId);
		validation = {
			checking: false,
			ok: result.valid,
			message: result.valid
				? `Valid · digest ${result.manifestDigest.slice(0, 18) || 'unavailable offline'}…`
				: result.diagnostics.map((d) => d.message).join('; ') || 'Invalid'
		};
	}

	let selectedNode = $derived(graph?.nodes.find((node) => node.id === selectedNodeId) ?? null);

	type Positioned = BuildNode & { x: number; y: number };

	let positioned = $derived(layout(graph));

	function layout(graph: SystemGraph | null): Positioned[] {
		if (!graph) return [];
		const incoming = new Map<string, string[]>();
		for (const node of graph.nodes) incoming.set(node.id, []);
		for (const edge of graph.edges) incoming.get(edge.targetId)?.push(edge.sourceId);

		const layerOf = new Map<string, number>();
		function resolve(id: string, seen: Set<string>): number {
			if (layerOf.has(id)) return layerOf.get(id) ?? 0;
			if (seen.has(id)) return 0;
			seen.add(id);
			const predecessors = incoming.get(id) ?? [];
			const value =
				predecessors.length === 0 ? 0 : 1 + Math.max(...predecessors.map((p) => resolve(p, seen)));
			layerOf.set(id, value);
			return value;
		}
		for (const node of graph.nodes) resolve(node.id, new Set());

		const layers = new Map<number, BuildNode[]>();
		for (const node of graph.nodes) {
			const layer = layerOf.get(node.id) ?? 0;
			const bucket = layers.get(layer);
			if (bucket) bucket.push(node);
			else layers.set(layer, [node]);
		}

		const layerCount = layers.size === 0 ? 1 : Math.max(...layers.keys()) + 1;
		const columnWidth = 100 / (layerCount + 1);
		const result: Positioned[] = [];
		for (const [layer, nodes] of layers) {
			const ordered = reversed ? [...nodes].reverse() : nodes;
			const rowHeight = 100 / (ordered.length + 1);
			ordered.forEach((node, index) => {
				result.push({ ...node, x: columnWidth * (layer + 1), y: rowHeight * (index + 1) });
			});
		}
		return result;
	}

	function positionOf(id: string) {
		return positioned.find((node) => node.id === id);
	}

	// The canvas uses the product palette as a stable role grammar. Labels
	// and shapes remain the primary identity channel; color reinforces them.
	function roleColor(node: BuildNode): string {
		if (node.kind === 'system') {
			switch (node.role) {
				case 'target':
					return 'var(--role-ingest)';
				case 'extractor':
					return 'var(--role-transform)';
				case 'indexer':
					return 'var(--role-index)';
				case 'fact-compiler':
					return 'var(--role-fact)';
				default:
					return 'var(--role-data)';
			}
		}
		return node.role === 'fact' ? 'var(--role-fact)' : 'var(--role-data)';
	}
</script>

<svelte:head>
	<title>{graph?.worldLabel ?? worldId} · Build · vux</title>
</svelte:head>

<div class="build-page">
	<p class="breadcrumb">Worlds / {graph?.worldLabel ?? worldId} / System</p>

	<header class="build-header">
		<div class="build-title">
			<h1>{graph?.worldLabel ?? worldId}</h1>
			{#if graph}
				<span class="status-badge" class:valid={graph.valid} class:invalid={!graph.valid}>
					{graph.valid ? 'Valid' : 'Invalid'}
				</span>
			{/if}
		</div>
		<div class="build-actions">
			<button onclick={runValidate} disabled={validation.checking}>
				{validation.checking ? 'Validating…' : 'Validate'}
			</button>
			<button
				class="deploy"
				disabled
				title="Deployment isn't wired up in this build — vapi has no valled/k8s integration yet"
			>
				Deploy
			</button>
		</div>
	</header>

	{#if validation.message}
		<p class="validation-message" class:ok={validation.ok} class:bad={validation.ok === false}>
			{validation.message}
		</p>
	{/if}

	<div class="build-toolbar">
		<button
			disabled
			title="Authoring new roots isn't wired up yet — this canvas renders compiled worlds only"
		>
			＋ Add root
		</button>
		<button onclick={() => (reversed = !reversed)}>⇄ Arrange branches</button>
		<ul class="role-legend" aria-label="Node color legend">
			<li><span style="--swatch:var(--role-ingest)"></span>Ingest</li>
			<li><span style="--swatch:var(--role-transform)"></span>Extract</li>
			<li><span style="--swatch:var(--role-fact)"></span>Fact</li>
			<li><span style="--swatch:var(--role-index)"></span>Index</li>
			<li><span style="--swatch:var(--role-data)"></span>Data</li>
		</ul>
		<div class="api-state" class:live={apiStatus === 'live'} class:fallback={apiStatus === 'fallback'}>
			<span></span>{apiStatus === 'live' ? 'vapi live' : apiStatus === 'fallback' ? 'local fixtures' : 'connecting'}
		</div>
	</div>

	<div class="canvas-row">
		<div class="build-canvas">
			{#if graph && positioned.length > 0}
				<svg class="build-edges" aria-hidden="true">
					{#each graph.edges as edge}
						{@const from = positionOf(edge.sourceId)}
						{@const to = positionOf(edge.targetId)}
						{#if from && to}
							<line x1={`${from.x}%`} y1={`${from.y}%`} x2={`${to.x}%`} y2={`${to.y}%`} />
						{/if}
					{/each}
				</svg>
				{#each positioned as node}
					<button
						class="build-node"
						class:selected={selectedNodeId === node.id}
						style={`left:${node.x}%;top:${node.y}%;--node-color:${roleColor(node)}`}
						onclick={() => (selectedNodeId = node.id)}
					>
						<span class="node-kind">{node.kind === 'system' ? '◆' : '●'}</span>
						<b>{node.label}</b>
						<small>{node.role}</small>
					</button>
				{/each}
			{:else if apiStatus === 'loading'}
				<p class="canvas-message">Compiling…</p>
			{:else if graph}
				<div class="canvas-message">
					<p>“{worldId}” didn't compile.</p>
					{#each graph.diagnostics as diagnostic}
						<p class="diagnostic">{diagnostic.message}</p>
					{/each}
				</div>
			{:else}
				<p class="canvas-message">Unknown world “{worldId}”.</p>
			{/if}
		</div>

		{#if selectedNode}
			<aside class="node-inspector">
				<span class="eyebrow">{selectedNode.kind === 'system' ? 'System' : 'Blueprint'}</span>
				<h2>{selectedNode.label}</h2>
				<dl>
					<dt>Role</dt>
					<dd>{selectedNode.role || '—'}</dd>
					<dt>{selectedNode.kind === 'system' ? 'Uses' : 'Version'}</dt>
					<dd>{selectedNode.detail || '—'}</dd>
				</dl>
				<button onclick={() => (selectedNodeId = null)}>Close</button>
			</aside>
		{/if}
	</div>

	<footer class="status-bar">
		{#if graph}
			{graph.valid ? 'Valid system' : 'Invalid system'} · {graph.blueprintCount} blueprint{graph.blueprintCount === 1 ? '' : 's'}
			· {graph.parallelPathCount} parallel path{graph.parallelPathCount === 1 ? '' : 's'} · Click any node to inspect it
		{:else}
			—
		{/if}
	</footer>
</div>

<style>
	.build-page { display: flex; flex-direction: column; min-height: 100vh; padding: 22px 28px 0; }
	.breadcrumb { margin: 0 0 10px; color: var(--muted-low); font-size: 11px; }
	.build-header { display: flex; align-items: center; justify-content: space-between; gap: 16px; }
	.build-title { display: flex; align-items: center; gap: 10px; }
	.build-title h1 { margin: 0; font-family: Georgia, serif; font-size: 26px; font-weight: 500; }
	.status-badge { padding: 3px 9px; border-radius: 20px; font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; }
	.status-badge.valid { background: color-mix(in srgb, var(--status-good) 16%, transparent); color: #9bd6a6; }
	.status-badge.invalid { background: color-mix(in srgb, var(--status-critical) 16%, transparent); color: #e39b9b; }
	.build-actions { display: flex; gap: 9px; }
	.build-actions button { height: 36px; padding: 0 14px; border: 1px solid var(--line-strong); border-radius: 9px; background: var(--ink); color: inherit; cursor: pointer; }
	.build-actions button:hover:not(:disabled) { background: var(--ink-raised); }
	.build-actions button:disabled { opacity: 0.45; cursor: not-allowed; }
	.build-actions .deploy { border-color: var(--neon-indigo); background: linear-gradient(180deg, var(--brand), #273aa7); box-shadow: 0 0 16px rgba(69, 90, 220, 0.25); }

	.validation-message { margin: 10px 0 0; padding: 8px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--ink); color: var(--muted); font-size: 12px; }
	.validation-message.ok { color: #9bd6a6; }
	.validation-message.bad { color: #e39b9b; }

	.build-toolbar { display: flex; align-items: center; gap: 9px; margin: 16px 0; }
	.build-toolbar button { height: 34px; padding: 0 12px; border: 1px solid var(--line-strong); border-radius: 8px; background: var(--ink); color: inherit; font-size: 12px; cursor: pointer; }
	.build-toolbar button:hover:not(:disabled) { background: var(--ink-raised); }
	.build-toolbar button:disabled { opacity: 0.45; cursor: not-allowed; }
	.role-legend { display: flex; align-items: center; gap: 12px; margin: 0 0 0 8px; padding: 0; list-style: none; color: var(--muted); font-size: 10px; text-transform: uppercase; letter-spacing: 0.05em; }
	.role-legend li { display: flex; align-items: center; gap: 5px; }
	.role-legend span { width: 8px; height: 8px; border-radius: 50%; background: var(--swatch); box-shadow: 0 0 8px color-mix(in srgb, var(--swatch) 70%, transparent); }
	.api-state { display: flex; align-items: center; gap: 0.42rem; margin-left: auto; color: var(--muted); font-size: 0.68rem; letter-spacing: 0.08em; text-transform: uppercase; white-space: nowrap; }
	.api-state span { width: 0.42rem; height: 0.42rem; border-radius: 50%; background: var(--muted-low); }
	.api-state.live { color: #b7d8bd; }
	.api-state.live span { background: var(--status-good); box-shadow: 0 0 8px color-mix(in srgb, var(--status-good) 50%, transparent); }
	.api-state.fallback { color: #f0d5a0; }
	.api-state.fallback span { background: var(--status-warning); }

	.canvas-row { display: flex; flex: 1; gap: 16px; min-height: 0; padding-bottom: 16px; }
	.build-canvas { position: relative; flex: 1; min-height: 480px; overflow: hidden; border: 1px solid var(--line); border-radius: 14px; background-color: var(--black); background-image: radial-gradient(#132331 1px, transparent 1px), radial-gradient(circle at 48% 50%, rgba(23, 85, 122, .08), transparent 45%); background-size: 22px 22px, 100% 100%; }
	.canvas-message { position: absolute; inset: 0; display: grid; place-items: center; padding: 20px; color: var(--muted); font-size: 13px; text-align: center; }
	.canvas-message .diagnostic { margin: 4px 0 0; color: #e39b9b; font-size: 11px; }
	.build-edges { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; }
	.build-edges line { stroke: var(--neon-blue); stroke-width: 1.8; filter: drop-shadow(0 0 4px rgba(42, 142, 197, .62)); }
	.build-node { position: absolute; z-index: 2; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 2px; width: 120px; padding: 10px 8px; border: 1px solid color-mix(in srgb, var(--node-color) 72%, var(--line)); border-radius: 12px; transform: translate(-50%, -50%); background: color-mix(in srgb, var(--node-color) 10%, var(--ink)); color: inherit; cursor: pointer; text-align: center; box-shadow: 0 10px 28px rgba(0, 0, 0, .36), inset 0 0 18px color-mix(in srgb, var(--node-color) 8%, transparent); }
	.build-node:hover, .build-node.selected { border-color: var(--node-color); box-shadow: 0 0 0 3px color-mix(in srgb, var(--node-color) 18%, transparent), 0 0 24px color-mix(in srgb, var(--node-color) 46%, transparent); }
	.build-node .node-kind { color: var(--node-color); font-size: 13px; }
	.build-node b { max-width: 104px; overflow: hidden; font-size: 11px; font-weight: 600; text-overflow: ellipsis; white-space: nowrap; }
	.build-node small { color: var(--muted); font-size: 9px; text-transform: uppercase; letter-spacing: 0.06em; }

	.node-inspector { flex: 0 0 260px; padding: 18px; border: 1px solid var(--line); border-radius: 14px; background: linear-gradient(180deg, var(--black-raised), #070b11); }
	.node-inspector .eyebrow { color: var(--muted); font-size: 10px; text-transform: uppercase; letter-spacing: 0.12em; }
	.node-inspector h2 { margin: 8px 0 14px; font-family: Georgia, serif; font-size: 19px; font-weight: 500; word-break: break-word; }
	.node-inspector dl { margin: 0 0 16px; }
	.node-inspector dt { color: var(--muted-low); font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; }
	.node-inspector dd { margin: 2px 0 12px; font-size: 12px; }
	.node-inspector button { height: 32px; padding: 0 12px; border: 1px solid var(--line-strong); border-radius: 8px; background: var(--ink); color: inherit; cursor: pointer; }

	.status-bar { padding: 12px 4px 18px; color: var(--muted-low); font-size: 11px; }
</style>
