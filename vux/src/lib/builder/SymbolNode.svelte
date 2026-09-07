<script lang="ts">
	import SymbolGlyph from './SymbolGlyph.svelte';
	import { KIND_COLOR, KIND_LABEL, type SymbolKind } from './model';
	import type { PositionedSymbol } from './layout';

	let {
		symbol,
		selected = false,
		invalid = false,
		linking = false,
		linkable = false,
		onselect,
		ongrab,
		onstartlink,
		oncompletelink
	}: {
		symbol: PositionedSymbol;
		selected?: boolean;
		invalid?: boolean;
		/** This symbol is the one a link is currently being dragged from. */
		linking?: boolean;
		/** A link is in flight and could legally land here. */
		linkable?: boolean;
		onselect: (id: string) => void;
		ongrab: (id: string, event: PointerEvent) => void;
		onstartlink: (id: string, event: PointerEvent) => void;
		oncompletelink: (id: string) => void;
	} = $props();

	let color = $derived(KIND_COLOR[symbol.kind as SymbolKind]);
	let caption = $derived(
		symbol.annotation
			? `${KIND_LABEL[symbol.kind]} · ${symbol.annotation}`
			: KIND_LABEL[symbol.kind]
	);
</script>

<div
	class="symbol"
	class:selected
	class:invalid
	class:linking
	class:linkable
	style={`left:${symbol.x}%; top:${symbol.y}%; --ring:${color}`}
>
	<button
		class="ring"
		type="button"
		aria-label={`${symbol.label}, ${caption}`}
		aria-pressed={selected}
		onpointerdown={(event) => {
			if (linkable) {
				oncompletelink(symbol.id);
				return;
			}
			ongrab(symbol.id, event);
		}}
		onclick={() => onselect(symbol.id)}
	>
		<span class="glyph"><SymbolGlyph kind={symbol.kind} /></span>
	</button>

	<!-- The outbound handle only appears on hover or selection: the canvas
	     should read as a diagram at rest and become a tool on approach. -->
	<button
		class="handle"
		type="button"
		aria-label={`Draw a connection from ${symbol.label}`}
		onpointerdown={(event) => {
			event.stopPropagation();
			onstartlink(symbol.id, event);
		}}
	></button>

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

	.symbol.linkable .ring {
		border-style: dashed;
		border-color: var(--brand-strong);
	}
	.symbol.linking .ring {
		border-color: var(--brand-strong);
	}

	.handle {
		position: absolute;
		top: 46px;
		right: 12px;
		width: 13px;
		height: 13px;
		padding: 0;
		border: 2px solid var(--black);
		border-radius: 50%;
		background: var(--palette-orange);
		opacity: 0;
		cursor: crosshair;
		box-shadow: 0 0 12px rgba(236, 135, 48, 0.75);
		transition: opacity 120ms ease;
	}
	.symbol:hover .handle,
	.symbol.selected .handle,
	.handle:focus-visible {
		opacity: 1;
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
