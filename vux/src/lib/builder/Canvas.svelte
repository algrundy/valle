<script lang="ts">
	import SymbolNode from './SymbolNode.svelte';
	import { feedbackLinkPath, layoutComposition, linkPath, type PositionedSymbol } from './layout';
	import {
		KIND_COLOR,
		feedbackLinkIds,
		findEntry,
		inputAtCapacity,
		portAnchorKey,
		resolvePort,
		type CanvasLayout,
		type CatalogEntry,
		type Composition,
		type ConnectRequest,
		type Diagnostic,
		type LinkEndpoint
	} from './model';

	let {
		composition,
		layout,
		catalog,
		diagnostics = [],
		selectedId = null,
		selectedLinkId = null,
		onselect,
		onselectlink,
		onmovestart,
		onmove,
		onconnect,
		onunlink
	}: {
		composition: Composition;
		layout: CanvasLayout;
		catalog: CatalogEntry[];
		diagnostics?: Diagnostic[];
		selectedId?: string | null;
		selectedLinkId?: string | null;
		onselect: (id: string | null) => void;
		onselectlink: (id: string | null) => void;
		/** Fired once per drag gesture, before the first `onmove` — the right
		 *  place to snapshot undo history without one entry per pixel. */
		onmovestart?: (symbolId: string) => void;
		onmove: (id: string, x: number, y: number) => void;
		onconnect: (request: ConnectRequest) => void;
		onunlink: (linkId: string) => void;
	} = $props();

	let surface = $state<HTMLDivElement | null>(null);

	// Dragging a symbol and drawing a link are the same pointer session with
	// different intent. A `link` session with `pointerId: null` is one begun
	// from the keyboard instead of a pointer.
	type Session =
		| { mode: 'move'; symbolId: string; pointerId: number }
		| {
				mode: 'link';
				pointerId: number | null;
				from: LinkEndpoint;
				fromContract: string;
				x: number;
				y: number;
			};
	let session = $state<Session | null>(null);
	let keyboardFocusIndex = $state(0);

	// Real DOM handles, keyed by `portAnchorKey`. Never persisted — anchors
	// are re-measured from these after every render and resize.
	const portElements = new Map<string, HTMLButtonElement>();
	let portRegistryVersion = $state(0);
	let resizeTick = $state(0);
	let anchors = $state<Map<string, { x: number; y: number }>>(new Map());

	let laidOut = $derived(layoutComposition(composition, layout));
	let entryOf = $derived(
		new Map(composition.symbols.map((symbol) => [symbol.id, findEntry(catalog, symbol.catalogRef)]))
	);

	let invalidIds = $derived(
		new Set(
			diagnostics
				.filter((diagnostic) => diagnostic.severity === 'error' && diagnostic.anchor.symbolId)
				.map((diagnostic) => diagnostic.anchor.symbolId as string)
		)
	);
	let invalidLinkIds = $derived(
		new Set(
			diagnostics
				.filter((diagnostic) => diagnostic.severity === 'error' && diagnostic.anchor.linkId)
				.map((diagnostic) => diagnostic.anchor.linkId as string)
		)
	);

	/** Symbols whose input, right now, would legally accept the link in
	 *  flight: matching contract, distinct symbol, free cardinality. Empty when no
	 *  link session is active. */
	let compatibleInputs = $derived.by((): LinkEndpoint[] => {
		if (!session || session.mode !== 'link') return [];
		const list: LinkEndpoint[] = [];
		for (const symbol of composition.symbols) {
			const entry = entryOf.get(symbol.id);
			if (!entry) continue;
			for (const port of entry.consumes) {
				if (port.carries !== session.fromContract) continue;
				if (session.from.symbolId === symbol.id) continue;
				const to: LinkEndpoint = { symbolId: symbol.id, port: port.name };
				if (inputAtCapacity(composition, catalog, to)) continue;
				list.push(to);
			}
		}
		return list;
	});
	let compatibleInputKeys = $derived(
		new Set(compatibleInputs.map((endpoint) => portAnchorKey(endpoint.symbolId, 'in', endpoint.port)))
	);
	let feedbackIds = $derived(feedbackLinkIds(composition));

	let edges = $derived.by(() => {
		const bySymbol = new Map(laidOut.symbols.map((symbol) => [symbol.id, symbol]));
		const result: {
			id: string;
			linkId: string;
			from: { x: number; y: number };
			to: { x: number; y: number };
			fromColor: string;
			toColor: string;
			label: string;
			invalid: boolean;
			feedback: boolean;
		}[] = [];
		for (const link of composition.links) {
			const fromSymbol = bySymbol.get(link.fromSymbolId);
			const toSymbol = bySymbol.get(link.toSymbolId);
			if (!fromSymbol || !toSymbol) continue;
			const fromPort = resolvePort(entryOf.get(link.fromSymbolId), 'produces', link.fromPort);
			const toPort = resolvePort(entryOf.get(link.toSymbolId), 'consumes', link.toPort);
			const from = (fromPort && anchors.get(portAnchorKey(link.fromSymbolId, 'out', fromPort.name))) ?? {
				x: fromSymbol.x,
				y: fromSymbol.y
			};
			const to = (toPort && anchors.get(portAnchorKey(link.toSymbolId, 'in', toPort.name))) ?? {
				x: toSymbol.x,
				y: toSymbol.y
			};
			result.push({
				id: link.id,
				linkId: link.id,
				from,
				to,
				fromColor: KIND_COLOR[fromSymbol.kind],
				toColor: KIND_COLOR[toSymbol.kind],
				label: `${fromPort?.label ?? (link.fromPort || 'output')} → ${toPort?.label ?? (link.toPort || 'input')}`,
				invalid: invalidLinkIds.has(link.id),
				feedback: feedbackIds.has(link.id)
			});
		}
		return result;
	});

	let draftOrigin = $derived.by(() => {
		if (!session || session.mode !== 'link') return null;
		const from = session.from;
		const anchor = anchors.get(portAnchorKey(from.symbolId, 'out', from.port));
		if (anchor) return anchor;
		const symbol = laidOut.symbols.find((item) => item.id === from.symbolId);
		return symbol ? { x: symbol.x, y: symbol.y } : null;
	});

	function toPercent(event: PointerEvent): { x: number; y: number } {
		const rect = surface?.getBoundingClientRect();
		if (!rect) return { x: 50, y: 50 };
		return {
			x: ((event.clientX - rect.left) / rect.width) * 100,
			y: ((event.clientY - rect.top) / rect.height) * 100
		};
	}

	function clamp(value: number, low: number, high: number): number {
		return Math.min(high, Math.max(low, value));
	}

	function grabMove(symbolId: string, event: PointerEvent) {
		(event.currentTarget as HTMLElement)?.setPointerCapture?.(event.pointerId);
		onmovestart?.(symbolId);
		session = { mode: 'move', symbolId, pointerId: event.pointerId };
	}

	function portPointerDown(
		symbolId: string,
		direction: 'in' | 'out',
		port: string,
		contract: string,
		event: PointerEvent
	) {
		if (direction !== 'out') return;
		(event.currentTarget as HTMLElement)?.setPointerCapture?.(event.pointerId);
		const point = toPercent(event);
		session = {
			mode: 'link',
			pointerId: event.pointerId,
			from: { symbolId, port },
			fromContract: contract,
			x: point.x,
			y: point.y
		};
	}

	function portKeyDown(
		symbolId: string,
		direction: 'in' | 'out',
		port: string,
		contract: string,
		event: KeyboardEvent
	) {
		if (session?.mode === 'link' && session.pointerId === null) return;
		if (direction !== 'out') return;
		if (event.key !== 'Enter' && event.key !== ' ') return;
		event.preventDefault();
		session = {
			mode: 'link',
			pointerId: null,
			from: { symbolId, port },
			fromContract: contract,
			x: 0,
			y: 0
		};
		keyboardFocusIndex = 0;
		queueMicrotask(focusKeyboardCandidate);
	}

	function focusKeyboardCandidate() {
		const target = compatibleInputs[keyboardFocusIndex];
		if (!target) return;
		portElements.get(portAnchorKey(target.symbolId, 'in', target.port))?.focus();
	}

	function moveKeyboardFocus(delta: number) {
		const count = compatibleInputs.length;
		if (count === 0) return;
		keyboardFocusIndex = (keyboardFocusIndex + delta + count) % count;
		focusKeyboardCandidate();
	}

	function confirmKeyboardLink() {
		if (session?.mode !== 'link') return;
		const target = compatibleInputs[keyboardFocusIndex];
		if (target) onconnect({ from: session.from, to: target });
		session = null;
	}

	$effect(() => {
		if (!session) return;
		function onKeyDown(event: KeyboardEvent) {
			if (event.key === 'Escape') {
				event.preventDefault();
				session = null;
				return;
			}
			if (session?.mode !== 'link' || session.pointerId !== null) return;
			if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
				event.preventDefault();
				moveKeyboardFocus(1);
			} else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
				event.preventDefault();
				moveKeyboardFocus(-1);
			} else if (event.key === 'Enter' || event.key === ' ') {
				event.preventDefault();
				confirmKeyboardLink();
			}
		}
		window.addEventListener('keydown', onKeyDown);
		return () => window.removeEventListener('keydown', onKeyDown);
	});

	function pointerMove(event: PointerEvent) {
		if (!session) return;
		if (session.mode === 'move' && session.pointerId === event.pointerId) {
			const point = toPercent(event);
			onmove(session.symbolId, clamp(point.x, 6, 94), clamp(point.y, 8, 92));
		} else if (session.mode === 'link' && session.pointerId === event.pointerId) {
			const point = toPercent(event);
			session = { ...session, x: point.x, y: point.y };
		}
	}

	function pointerUp(event: PointerEvent) {
		if (session?.mode === 'link' && session.pointerId === event.pointerId) {
			completePointerLink(event.clientX, event.clientY);
		}
		endSession(event);
	}

	function completePointerLink(clientX: number, clientY: number) {
		if (session?.mode !== 'link') return;
		const target = document.elementFromPoint(clientX, clientY) as HTMLElement | null;
		const button = target?.closest('[data-direction="in"]') as HTMLElement | null;
		if (!button) return;
		const symbolId = button.dataset.symbolId;
		const port = button.dataset.port;
		if (!symbolId || port === undefined) return;
		if (!compatibleInputKeys.has(portAnchorKey(symbolId, 'in', port))) return;
		onconnect({ from: session.from, to: { symbolId, port } });
	}

	function endSession(event?: PointerEvent) {
		if (event && session?.pointerId != null) {
			try {
				(event.target as Element).releasePointerCapture?.(event.pointerId);
			} catch {
				/* already released */
			}
		}
		session = null;
	}

	function registerPort(key: string, el: HTMLButtonElement | null) {
		if (el) portElements.set(key, el);
		else portElements.delete(key);
		portRegistryVersion += 1;
	}

	function measureAnchors() {
		const rect = surface?.getBoundingClientRect();
		if (!rect || rect.width === 0 || rect.height === 0) return;
		const next = new Map<string, { x: number; y: number }>();
		for (const [key, el] of portElements) {
			const box = el.getBoundingClientRect();
			next.set(key, {
				x: ((box.left + box.width / 2 - rect.left) / rect.width) * 100,
				y: ((box.top + box.height / 2 - rect.top) / rect.height) * 100
			});
		}
		anchors = next;
	}

	$effect(() => {
		void portRegistryVersion;
		void laidOut;
		void resizeTick;
		measureAnchors();
	});

	$effect(() => {
		if (!surface) return;
		const observer = new ResizeObserver(() => {
			resizeTick += 1;
		});
		observer.observe(surface);
		return () => observer.disconnect();
	});

	function linkKeyDown(linkId: string, event: KeyboardEvent) {
		if (event.key === 'Delete' || event.key === 'Backspace') {
			event.preventDefault();
			onunlink(linkId);
		}
	}
</script>

<div
	class="canvas"
	bind:this={surface}
	role="application"
	aria-label="System builder canvas"
	onpointermove={pointerMove}
	onpointerup={pointerUp}
	onpointercancel={endSession}
	onpointerdown={(event) => {
		if (event.target === surface) {
			onselect(null);
			onselectlink(null);
		}
	}}
>
	{#if laidOut.symbols.length === 0}
		<div class="empty">
			<p>Nothing placed yet.</p>
			<p class="hint">Add a root to start building this system.</p>
		</div>
	{:else}
		<svg class="wires" aria-hidden="false" preserveAspectRatio="none" viewBox="0 0 100 100">
			<defs>
				{#each edges as edge (edge.id)}
					<linearGradient
						id={`wire-${edge.id}`}
						gradientUnits="userSpaceOnUse"
						x1={edge.from.x}
						y1={edge.from.y}
						x2={edge.to.x}
						y2={edge.to.y}
					>
						<stop offset="0%" stop-color={edge.fromColor} />
						<stop offset="100%" stop-color={edge.toColor} />
					</linearGradient>
				{/each}
			</defs>

			{#each edges as edge (edge.id)}
				<path class="wire-shadow" d={edge.feedback ? feedbackLinkPath(edge.from, edge.to) : linkPath(edge.from, edge.to)} vector-effect="non-scaling-stroke" />
				<path
					class="wire"
					class:selected={selectedLinkId === edge.linkId}
					class:invalid={edge.invalid}
					class:feedback={edge.feedback}
					d={edge.feedback ? feedbackLinkPath(edge.from, edge.to) : linkPath(edge.from, edge.to)}
					stroke={`url(#wire-${edge.id})`}
					vector-effect="non-scaling-stroke"
					tabindex={0}
					role="button"
					aria-label={`${edge.feedback ? 'Feedback connection' : 'Connection'}, ${edge.label}. Press Delete to remove.`}
					onclick={(event) => {
						event.stopPropagation();
						onselectlink(edge.linkId);
					}}
					onkeydown={(event) => linkKeyDown(edge.linkId, event)}
				/>
				{#if selectedLinkId === edge.linkId}
					{@const midX = (edge.from.x + edge.to.x) / 2}
					{@const midY = (edge.from.y + edge.to.y) / 2}
					<g
						class="wire-delete"
						tabindex={0}
						role="button"
						aria-label={`Remove connection, ${edge.label}`}
						onclick={(event) => {
							event.stopPropagation();
							onunlink(edge.linkId);
						}}
						onkeydown={(event) => {
							if (event.key === 'Enter' || event.key === ' ') {
								event.preventDefault();
								onunlink(edge.linkId);
							}
						}}
					>
						<circle cx={midX} cy={midY} r="3.2" />
						<text x={midX} y={midY + 1.1} text-anchor="middle">✕</text>
					</g>
				{/if}
			{/each}

			{#if session?.mode === 'link' && draftOrigin}
				<path
					class="wire-draft"
					d={linkPath(draftOrigin, { x: session.x, y: session.y })}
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
				entry={entryOf.get(symbol.id)}
				selected={selectedId === symbol.id}
				invalid={invalidIds.has(symbol.id)}
				linkingActive={session?.mode === 'link'}
				{compatibleInputKeys}
				onselect={(id) => {
					onselect(id);
					onselectlink(null);
				}}
				ongrabmove={grabMove}
				onportpointerdown={portPointerDown}
				onportkeydown={portKeyDown}
				onportregister={registerPort}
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
		cursor: pointer;
	}
	.wire:focus-visible,
	.wire.selected {
		stroke-width: 3.4;
		opacity: 1;
	}
	.wire.invalid {
		stroke: var(--status-critical);
	}
	.wire.feedback {
		stroke-dasharray: 4 3;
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
	.wire-delete {
		cursor: pointer;
	}
	.wire-delete circle {
		fill: var(--black);
		stroke: var(--status-critical);
		stroke-width: 0.6;
	}
	.wire-delete text {
		fill: #e39b9b;
		font-size: 3.4px;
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
