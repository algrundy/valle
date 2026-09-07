<script lang="ts">
	import SymbolNode from './SymbolNode.svelte';
	import { layoutComposition, linkPath, linksWithEndpoints, type PositionedSymbol } from './layout';
	import {
		KIND_COLOR,
		wouldCycle,
		linkExists,
		type CanvasLayout,
		type Composition,
		type Diagnostic
	} from './model';

	let {
		composition,
		layout,
		diagnostics = [],
		selectedId = null,
		onselect,
		onmove,
		onconnect
	}: {
		composition: Composition;
		layout: CanvasLayout;
		diagnostics?: Diagnostic[];
		selectedId?: string | null;
		onselect: (id: string | null) => void;
		onmove: (id: string, x: number, y: number) => void;
		onconnect: (fromId: string, toId: string) => void;
	} = $props();

	let surface = $state<HTMLDivElement | null>(null);

	// Dragging a symbol and dragging a link are the same gesture with
	// different intent, so they share one pointer session and one cleanup.
	type Session =
		| { mode: 'move'; symbolId: string }
		| { mode: 'link'; fromId: string; x: number; y: number };
	let session = $state<Session | null>(null);

	let laidOut = $derived(layoutComposition(composition, layout));
	let edges = $derived(linksWithEndpoints(composition.links, laidOut.symbols));

	// Narrowed once here rather than inside the template: a link in flight is
	// the only session that draws anything.
	let draft = $derived(session?.mode === 'link' ? session : null);
	let draftOrigin = $derived(
		draft ? (laidOut.symbols.find((symbol) => symbol.id === draft.fromId) ?? null) : null
	);

	let invalidIds = $derived(
		new Set(
			diagnostics
				.filter((diagnostic) => diagnostic.severity === 'error' && diagnostic.anchor.symbolId)
				.map((diagnostic) => diagnostic.anchor.symbolId as string)
		)
	);

	/** Where a link in flight may legally land: not itself, not somewhere it
	 *  already goes, and not anywhere that would close a loop. */
	function isLinkable(symbolId: string): boolean {
		if (!session || session.mode !== 'link') return false;
		const from = session.fromId;
		if (from === symbolId) return false;
		if (linkExists(composition, from, symbolId)) return false;
		return !wouldCycle(composition, from, symbolId);
	}

	function toPercent(event: PointerEvent): { x: number; y: number } {
		const rect = surface?.getBoundingClientRect();
		if (!rect) return { x: 50, y: 50 };
		return {
			x: ((event.clientX - rect.left) / rect.width) * 100,
			y: ((event.clientY - rect.top) / rect.height) * 100
		};
	}

	function grab(symbolId: string, event: PointerEvent) {
		if (event.button !== 0) return;
		(event.currentTarget as HTMLElement)?.setPointerCapture?.(event.pointerId);
		session = { mode: 'move', symbolId };
	}

	function startLink(fromId: string, event: PointerEvent) {
		if (event.button !== 0) return;
		const point = toPercent(event);
		session = { mode: 'link', fromId, x: point.x, y: point.y };
	}

	function pointerMove(event: PointerEvent) {
		if (!session) return;
		const point = toPercent(event);
		if (session.mode === 'move') {
			onmove(session.symbolId, clamp(point.x, 6, 94), clamp(point.y, 8, 92));
		} else {
			session = { ...session, x: point.x, y: point.y };
		}
	}

	function completeLink(toId: string) {
		if (session?.mode === 'link' && isLinkable(toId)) {
			onconnect(session.fromId, toId);
		}
		session = null;
	}

	function endSession() {
		session = null;
	}

	function clamp(value: number, low: number, high: number): number {
		return Math.min(high, Math.max(low, value));
	}

	function colorOf(symbol: PositionedSymbol): string {
		return KIND_COLOR[symbol.kind];
	}
</script>

<div
	class="canvas"
	bind:this={surface}
	role="application"
	aria-label="System builder canvas"
	onpointermove={pointerMove}
	onpointerup={endSession}
	onpointerleave={endSession}
	onpointerdown={(event) => {
		if (event.target === surface) onselect(null);
	}}
>
	{#if laidOut.symbols.length === 0}
		<div class="empty">
			<p>Nothing placed yet.</p>
			<p class="hint">Add a root to start building this system.</p>
		</div>
	{:else}
		<svg class="wires" aria-hidden="true" preserveAspectRatio="none" viewBox="0 0 100 100">
			<defs>
				<!-- A link is painted from its source's colour to its target's,
				     so a branch announces where it is going before you read the
				     label at the end of it. -->
				{#each edges as edge (edge.link.id)}
					<linearGradient
						id={`wire-${edge.link.id}`}
						gradientUnits="userSpaceOnUse"
						x1={edge.from.x}
						y1={edge.from.y}
						x2={edge.to.x}
						y2={edge.to.y}
					>
						<stop offset="0%" stop-color={colorOf(edge.from)} />
						<stop offset="100%" stop-color={colorOf(edge.to)} />
					</linearGradient>
				{/each}
			</defs>

			{#each edges as edge (edge.link.id)}
				<path class="wire-shadow" d={linkPath(edge.from, edge.to)} vector-effect="non-scaling-stroke" />
				<path
					class="wire"
					d={linkPath(edge.from, edge.to)}
					stroke={`url(#wire-${edge.link.id})`}
					vector-effect="non-scaling-stroke"
				/>
			{/each}

			{#if draft && draftOrigin}
				<path
					class="wire-draft"
					d={linkPath(draftOrigin, { x: draft.x, y: draft.y })}
					vector-effect="non-scaling-stroke"
				/>
			{/if}
		</svg>

		<!-- Fork markers. Drawn, never stored: a junction is a consequence of
		     the graph, not a thing anybody placed. -->
		{#each laidOut.junctions as junction (junction.id)}
			<span class="junction" style={`left:${junction.x}%; top:${junction.y}%`} aria-hidden="true">
				＋
			</span>
		{/each}

		{#each laidOut.symbols as symbol (symbol.id)}
			<SymbolNode
				{symbol}
				selected={selectedId === symbol.id}
				invalid={invalidIds.has(symbol.id)}
				linking={draft?.fromId === symbol.id}
				linkable={isLinkable(symbol.id)}
				{onselect}
				ongrab={grab}
				onstartlink={startLink}
				oncompletelink={completeLink}
			/>
		{/each}
	{/if}
</div>

<style>
	.canvas {
		position: relative;
		flex: 1;
		min-height: 520px;
		overflow: hidden;
		border: 1px solid var(--line);
		border-radius: 14px;
		background-color: var(--black);
		background-image:
			radial-gradient(#132331 1px, transparent 1px),
			radial-gradient(circle at 52% 48%, rgba(23, 85, 122, 0.07), transparent 46%);
		background-size: 22px 22px, 100% 100%;
		touch-action: none;
	}

	.wires {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
		overflow: visible;
	}
	.wire {
		fill: none;
		stroke-width: 2.4;
		stroke-linecap: round;
		opacity: 0.95;
	}
	/* A dark underlay keeps a bright wire legible where it crosses the dot
	   grid, without dimming the wire itself. */
	.wire-shadow {
		fill: none;
		stroke: rgba(3, 6, 10, 0.9);
		stroke-width: 7;
		stroke-linecap: round;
	}
	.wire-draft {
		fill: none;
		stroke: var(--brand-strong);
		stroke-width: 2;
		stroke-dasharray: 5 5;
		opacity: 0.85;
	}

	.junction {
		position: absolute;
		z-index: 2;
		display: grid;
		place-items: center;
		width: 26px;
		height: 26px;
		transform: translate(-50%, -50%);
		border: 1px solid var(--line-strong);
		border-radius: 50%;
		background: var(--black);
		color: var(--text-soft);
		font-size: 13px;
		line-height: 1;
		box-shadow: 0 0 0 4px rgba(5, 8, 13, 0.95);
	}

	.empty {
		position: absolute;
		inset: 0;
		display: grid;
		place-content: center;
		gap: 6px;
		color: var(--muted);
		font-size: 13px;
		text-align: center;
	}
	.empty .hint {
		color: var(--muted-low);
		font-size: 11px;
	}
	.empty p {
		margin: 0;
	}
</style>
