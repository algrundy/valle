<script lang="ts">
	import SymbolGlyph from './SymbolGlyph.svelte';
	import { KIND_COLOR, KIND_LABEL, portAnchorKey, type CatalogEntry, type SymbolKind } from './model';
	import type { PositionedSymbol } from './layout';

	let {
		symbol,
		entry,
		selected = false,
		invalid = false,
		linkingActive = false,
		compatibleInputKeys = new Set(),
		onselect,
		ongrabmove,
		onportpointerdown,
		onportkeydown,
		onportregister
	}: {
		symbol: PositionedSymbol;
		entry: CatalogEntry | undefined;
		selected?: boolean;
		invalid?: boolean;
		/** A link is currently being drawn (by pointer or keyboard), anywhere
		 *  on the canvas — dims inputs that aren't valid targets for it. */
		linkingActive?: boolean;
		compatibleInputKeys?: Set<string>;
		onselect: (id: string) => void;
		ongrabmove: (id: string, event: PointerEvent) => void;
		onportpointerdown: (
			symbolId: string,
			direction: 'in' | 'out',
			port: string,
			contract: string,
			event: PointerEvent
		) => void;
		onportkeydown: (
			symbolId: string,
			direction: 'in' | 'out',
			port: string,
			contract: string,
			event: KeyboardEvent
		) => void;
		onportregister: (key: string, el: HTMLButtonElement | null) => void;
	} = $props();

	let color = $derived(KIND_COLOR[symbol.kind as SymbolKind]);
	let caption = $derived(
		symbol.annotation
			? `${KIND_LABEL[symbol.kind]} · ${symbol.annotation}`
			: KIND_LABEL[symbol.kind]
	);

	let inputs = $derived(entry?.consumes ?? []);
	let outputs = $derived(entry?.produces ?? []);

	function offset(index: number, count: number): number {
		// Evenly spaced along the ring's vertical span, single port centred.
		if (count <= 1) return 50;
		const span = 70;
		const start = 50 - span / 2;
		return start + (span * index) / (count - 1);
	}

	function registerPort(node: HTMLButtonElement, key: string) {
		onportregister(key, node);
		return {
			destroy() {
				onportregister(key, null);
			}
		};
	}
</script>

<div
	class="symbol"
	class:selected
	class:invalid
	style={`left:${symbol.x}%; top:${symbol.y}%; --ring:${color}`}
>
	<button
		class="ring"
		type="button"
		aria-label={`${symbol.label}, ${caption}`}
		aria-pressed={selected}
		onpointerdown={(event) => {
			if (event.button !== 0) return;
			ongrabmove(symbol.id, event);
		}}
		onclick={() => onselect(symbol.id)}
	>
		<span class="glyph"><SymbolGlyph kind={symbol.kind} /></span>
	</button>

	{#each inputs as port, index (port.name)}
		{@const key = portAnchorKey(symbol.id, 'in', port.name)}
		<button
			class="port port-in"
			class:compatible={compatibleInputKeys.has(key)}
			class:dimmed={linkingActive && !compatibleInputKeys.has(key)}
			type="button"
			style={`top:${offset(index, inputs.length)}%`}
			data-symbol-id={symbol.id}
			data-direction="in"
			data-port={port.name}
			data-contract={port.carries}
			aria-label={`${symbol.label}, input, ${port.label}, ${port.carries}`}
			use:registerPort={key}
			onpointerdown={(event) => {
				if (event.button !== 0) return;
				event.stopPropagation();
			}}
			onkeydown={(event) => onportkeydown(symbol.id, 'in', port.name, port.carries, event)}
		></button>
	{/each}

	{#each outputs as port, index (port.name)}
		{@const key = portAnchorKey(symbol.id, 'out', port.name)}
		<button
			class="port port-out"
			type="button"
			style={`top:${offset(index, outputs.length)}%`}
			data-symbol-id={symbol.id}
			data-direction="out"
			data-port={port.name}
			data-contract={port.carries}
			aria-label={`${symbol.label}, output, ${port.label}, ${port.carries}`}
			use:registerPort={key}
			onpointerdown={(event) => {
				if (event.button !== 0) return;
				event.stopPropagation();
				onportpointerdown(symbol.id, 'out', port.name, port.carries, event);
			}}
			onkeydown={(event) => onportkeydown(symbol.id, 'out', port.name, port.carries, event)}
		></button>
	{/each}

	<div class="caption">
		<b>{symbol.label}</b>
		<small>{caption}</small>
	</div>
</div>

<style>
	.symbol {
		position: absolute;
		z-index: 3;
		display: flex;
		flex-direction: column;
		align-items: center;
		/* Positioned by its circle, not its bounding box, so the label can
		   grow downward without shifting the node off the link it sits on. */
		transform: translate(-50%, -50%);
		width: 132px;
	}

	.ring {
		position: relative;
		display: grid;
		place-items: center;
		width: 92px;
		height: 92px;
		padding: 0;
		border: 1.5px solid color-mix(in srgb, var(--ring) 78%, transparent);
		border-radius: 50%;
		background: radial-gradient(circle at 38% 28%, #101a26, var(--black) 74%);
		color: var(--ring);
		cursor: grab;
		box-shadow:
			0 0 0 1px rgba(5, 8, 13, 0.9),
			0 12px 34px rgba(0, 0, 0, 0.5),
			0 0 22px color-mix(in srgb, var(--ring) 26%, transparent),
			inset 0 0 24px color-mix(in srgb, var(--ring) 9%, transparent);
		transition:
			box-shadow 140ms ease,
			border-color 140ms ease;
	}
	.ring:active {
		cursor: grabbing;
	}
	.glyph {
		display: grid;
		place-items: center;
	}

	.symbol:hover .ring,
	.symbol.selected .ring {
		border-color: var(--ring);
		box-shadow:
			0 0 0 1px rgba(5, 8, 13, 0.9),
			0 12px 34px rgba(0, 0, 0, 0.5),
			0 0 34px color-mix(in srgb, var(--ring) 48%, transparent),
			inset 0 0 26px color-mix(in srgb, var(--ring) 14%, transparent);
	}
	.symbol.selected .ring {
		outline: 2px solid color-mix(in srgb, var(--ring) 55%, transparent);
		outline-offset: 5px;
	}

	/* An unresolved symbol states its problem in its own outline, so the
	   error list and the drawing never disagree about which one is broken. */
	.symbol.invalid .ring {
		border-color: var(--status-critical);
		box-shadow:
			0 0 0 1px rgba(5, 8, 13, 0.9),
			0 0 26px color-mix(in srgb, var(--status-critical) 40%, transparent);
	}
	.symbol.invalid .glyph {
		color: #f0a3a3;
	}

	.port {
		position: absolute;
		z-index: 4;
		width: 13px;
		height: 13px;
		padding: 0;
		border: 2px solid var(--black);
		border-radius: 50%;
		background: var(--palette-orange);
		cursor: crosshair;
		box-shadow: 0 0 10px rgba(236, 135, 48, 0.65);
		transition:
			opacity 120ms ease,
			transform 120ms ease,
			box-shadow 120ms ease;
		transform: translateY(-50%);
	}
	.port-in {
		left: 4px;
		background: #9fdcff;
		box-shadow: 0 0 10px rgba(159, 220, 255, 0.6);
	}
	.port-out {
		right: 4px;
	}
	.port:focus-visible {
		outline: 2px solid var(--brand-strong);
		outline-offset: 2px;
	}
	.port.compatible {
		transform: translateY(-50%) scale(1.35);
		box-shadow: 0 0 0 4px color-mix(in srgb, var(--brand-strong) 35%, transparent);
	}
	.port.dimmed {
		opacity: 0.28;
	}

	.caption {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 3px;
		margin-top: 12px;
		pointer-events: none;
		text-align: center;
	}
	.caption b {
		max-width: 132px;
		overflow: hidden;
		font-size: 13px;
		font-weight: 500;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.caption small {
		color: var(--muted);
		font-size: 9.5px;
		text-transform: uppercase;
		letter-spacing: 0.14em;
	}
</style>
