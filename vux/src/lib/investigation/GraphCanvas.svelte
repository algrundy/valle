<script lang="ts">
	import { onMount } from 'svelte';
	import { glyphs, type Entity, type Edge } from './model';
	let {
		nodes,
		edges,
		selectedId,
		onselect,
		onmove
	}: {
		nodes: Entity[];
		edges: Edge[];
		selectedId: string;
		onselect: (id: string) => void;
		onmove: (id: string, x: number, y: number) => void;
	} = $props();
	onMount(() => {
		const frame = requestAnimationFrame(fit);
		return () => cancelAnimationFrame(frame);
	});
	let host: HTMLDivElement;
	let width = $state(900);
	let height = $state(630);
	let zoom = $state(0.9);
	let pan = $state({ x: 0, y: 0 });
	let drag: { id: string | null; x: number; y: number; ox: number; oy: number } | null = null;
	let visible = $derived(
		nodes.filter((n) => {
			const x = n.x * zoom + pan.x;
			const y = n.y * zoom + pan.y;
			return x > -110 && x < width + 110 && y > -110 && y < height + 110;
		})
	);
	function down(e: PointerEvent, node?: Entity) {
		if (e.button !== 0) return;
		e.stopPropagation();
		host.setPointerCapture(e.pointerId);
		if (node) onselect(node.id);
		drag = {
			id: node?.id ?? null,
			x: e.clientX,
			y: e.clientY,
			ox: node?.x ?? pan.x,
			oy: node?.y ?? pan.y
		};
	}
	function move(e: PointerEvent) {
		if (!drag) return;
		const dx = e.clientX - drag.x;
		const dy = e.clientY - drag.y;
		if (drag.id) onmove(drag.id, drag.ox + dx / zoom, drag.oy + dy / zoom);
		else pan = { x: drag.ox + dx, y: drag.oy + dy };
	}
	function zoomTo(value: number, x = width / 2, y = height / 2) {
		const next = Math.min(1.8, Math.max(0.3, value));
		pan = { x: x - ((x - pan.x) * next) / zoom, y: y - ((y - pan.y) * next) / zoom };
		zoom = next;
	}
	function wheel(e: WheelEvent) {
		e.preventDefault();
		const rect = host.getBoundingClientRect();
		zoomTo(zoom * (e.deltaY > 0 ? 0.92 : 1.08), e.clientX - rect.left, e.clientY - rect.top);
	}
	function fit() {
		if (!nodes.length) return;
		const minX = Math.min(...nodes.map((n) => n.x)) - 100;
		const maxX = Math.max(...nodes.map((n) => n.x)) + 100;
		const minY = Math.min(...nodes.map((n) => n.y)) - 90;
		const maxY = Math.max(...nodes.map((n) => n.y)) + 90;
		zoom = Math.min(
			1.1,
			Math.max(0.3, Math.min(width / (maxX - minX), (height - 90) / (maxY - minY)))
		);
		pan = { x: (width - (maxX + minX) * zoom) / 2, y: (height - (maxY + minY) * zoom) / 2 };
	}
	function focusSelected() {
		const n = nodes.find((n) => n.id === selectedId);
		if (n) pan = { x: width / 2 - n.x * zoom, y: height / 2 - n.y * zoom };
	}
	function key(e: KeyboardEvent) {
		if (e.target !== host) return;
		const offsets: Record<string, [number, number]> = {
			ArrowLeft: [50, 0],
			ArrowRight: [-50, 0],
			ArrowUp: [0, 50],
			ArrowDown: [0, -50]
		};
		if (offsets[e.key]) {
			e.preventDefault();
			pan = { x: pan.x + offsets[e.key][0], y: pan.y + offsets[e.key][1] };
		} else if (e.key === '+' || e.key === '=') zoomTo(zoom + 0.1);
		else if (e.key === '-') zoomTo(zoom - 0.1);
		else if (e.key === '0') fit();
	}
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (This application canvas implements keyboard pan and zoom; child nodes are native buttons.) -->
<div
	class="graph dot-grid"
	bind:this={host}
	bind:clientWidth={width}
	bind:clientHeight={height}
	role="application"
	aria-label="Relationship map. Arrow keys pan, plus and minus zoom, zero fits all nodes."
	tabindex="0"
	onpointerdown={(e) => down(e)}
	onpointermove={move}
	onpointerup={() => (drag = null)}
	onpointercancel={() => (drag = null)}
	onwheel={wheel}
	onkeydown={key}
>
	<div class="map-caption"><i></i> Launch window <span>20–22 AUG 2025 · SAMPLE</span></div>
	<svg class="wires" {width} {height} aria-hidden="true"
		><g transform={`translate(${pan.x} ${pan.y}) scale(${zoom})`}>
			{#each edges as edge (edge.id)}{@const from = nodes.find(
					(n) => n.id === edge.from
				)}{@const to = nodes.find((n) => n.id === edge.to)}
				{#if from && to}<line
						class:highlight={edge.from === selectedId || edge.to === selectedId}
						x1={from.x}
						y1={from.y}
						x2={to.x}
						y2={to.y}
					/><text x={(from.x + to.x) / 2} y={(from.y + to.y) / 2 - 9}>{edge.label}</text>{/if}
			{/each}
		</g></svg
	>
	{#each visible as node (node.id)}<button
			class="map-node {node.kind}"
			class:chosen={selectedId === node.id}
			style:left={`${node.x * zoom + pan.x}px`}
			style:top={`${node.y * zoom + pan.y}px`}
			style:transform={`translate(-50%, -50%) scale(${zoom})`}
			onpointerdown={(e) => down(e, node)}
			onclick={() => onselect(node.id)}
			aria-label={`${node.label}, ${node.kind}. Inspect relationships.`}
			aria-pressed={selectedId === node.id}
			><span class="node-glyph">{glyphs[node.kind]}</span><b>{node.label}</b><small
				>{node.kind}</small
			><span class="node-count">{node.connections}</span></button
		>{/each}
	{#if !nodes.length}<div class="empty-state">
			<b>No matching entities</b>
			<p>Try a broader query or clear the type filter.</p>
		</div>{/if}
	<div
		class="map-bottom"
		onpointerdown={(e) => e.stopPropagation()}
		role="group"
		aria-label="Map controls"
	>
		<span>Drag to arrange · scroll to zoom</span>
		<div>
			<button aria-label="Zoom out" onclick={() => zoomTo(zoom - 0.1)}>−</button><span
				>{Math.round(zoom * 100)}%</span
			><button aria-label="Zoom in" onclick={() => zoomTo(zoom + 0.1)}>+</button><button
				onclick={fit}>Fit</button
			><button onclick={focusSelected}>Focus</button>
		</div>
	</div>
</div>

<style>
	.graph {
		position: relative;
		min-height: 580px;
		height: calc(100vh - 315px);
		overflow: hidden;
		touch-action: none;
		isolation: isolate;
		cursor: grab;
	}
	.graph:active {
		cursor: grabbing;
	}
	.wires {
		position: absolute;
		inset: 0;
		pointer-events: none;
	}
	.wires line {
		stroke: #304858;
		stroke-width: 1.2;
	}
	.wires line.highlight {
		stroke: #497594;
		stroke-width: 1.6;
	}
	.wires text {
		fill: #8a9aa9;
		font-size: 10px;
		text-anchor: middle;
		paint-order: stroke;
		stroke: var(--black);
		stroke-width: 6px;
		stroke-linejoin: round;
	}
	:global(.studio) .map-node {
		position: absolute;
		width: 126px;
		height: 126px;
		border-radius: 50%;
		padding: 14px 8px;
		display: flex;
		flex-direction: column;
		gap: 4px;
		background: radial-gradient(circle at 40% 20%, #182b41, #0b1521 75%);
		border: 1px solid #345b7a;
		box-shadow: 0 10px 30px #0007;
		cursor: grab;
		user-select: none;
	}
	:global(.studio) .map-node.chosen {
		border-color: #8999ff;
		box-shadow:
			0 0 0 5px #6076ff15,
			0 0 35px #455adc24;
	}
	:global(.studio) .map-node:hover {
		background: radial-gradient(circle at 40% 20%, #223855, #0f1a26 75%);
	}
	:global(.studio) .map-node.token {
		border-color: #6878c7;
		background: radial-gradient(circle at 40% 20%, #283251, #0e172a 80%);
		width: 146px;
		height: 146px;
	}
	:global(.studio) .map-node.document {
		border-radius: 20px;
		width: 130px;
		height: 108px;
		border-color: #60502f;
		background: radial-gradient(circle at 40% 20%, #30291e, #13171c 85%);
	}
	:global(.studio) .map-node.pool {
		border-color: #763b45;
		background: radial-gradient(circle at 40% 20%, #39232d, #131723 80%);
	}
	.map-node b {
		font-size: 12px;
		max-width: 115px;
		line-height: 1.4;
		text-align: center;
		font-weight: 550;
	}
	.map-node small {
		font-size: 8px;
		letter-spacing: 0.13em;
		text-transform: uppercase;
		color: var(--muted);
	}
	.node-glyph {
		display: grid;
		place-items: center;
		width: 28px;
		height: 28px;
		border-radius: 8px;
		background: #2a405a80;
		color: #94c9ec;
		font-size: 17px;
		margin-bottom: 5px;
	}
	.token .node-glyph {
		color: #b7c0ff;
		background: #455adc30;
	}
	.document .node-glyph {
		color: #e5ad70;
		background: #ec873020;
	}
	.pool .node-glyph {
		color: #eb9fa8;
		background: #df4a5620;
	}
	.node-count {
		position: absolute;
		right: -9px;
		top: 45%;
		width: 21px;
		height: 21px;
		display: grid;
		place-items: center;
		border: 1px solid #4a6088;
		background: #162438;
		border-radius: 50%;
		font: 9px monospace;
		color: #afc6e6;
	}
	.map-caption {
		position: absolute;
		z-index: 3;
		top: 19px;
		left: 20px;
		font-size: 11px;
		color: #bac7d4;
		padding: 9px 12px;
		border: 1px solid var(--line);
		border-radius: 6px;
		background: #080d14dc;
		pointer-events: none;
	}
	.map-caption i {
		display: inline-block;
		width: 6px;
		height: 6px;
		background: var(--neon-blue);
		border-radius: 50%;
		margin-right: 6px;
	}
	.map-caption span {
		margin-left: 15px;
		font-size: 9px;
		color: var(--muted);
		letter-spacing: 0.06em;
	}
	.map-bottom {
		position: absolute;
		left: 18px;
		right: 18px;
		bottom: 18px;
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 8px;
		pointer-events: none;
	}
	.map-bottom > span {
		font-size: 10px;
		color: var(--muted);
		background: #080d14dc;
		border: 1px solid var(--line);
		border-radius: 5px;
		padding: 9px;
	}
	.map-bottom > div {
		display: flex;
		align-items: center;
		gap: 4px;
		background: #080d14ee;
		border: 1px solid var(--line);
		border-radius: 6px;
		padding: 3px;
		pointer-events: auto;
	}
	.map-bottom button {
		min-height: 28px;
		padding: 5px 9px;
		background: transparent;
		border: 0;
	}
	.map-bottom div span {
		font: 10px monospace;
		color: var(--muted);
		padding: 0 4px;
	}
	@media (max-width: 760px) {
		.graph {
			height: 520px;
			min-height: 520px;
		}
		.map-caption span,
		.map-bottom > span {
			display: none;
		}
	}
</style>
