<script lang="ts">
	// The five marks a person can place. Each is a distinct silhouette, not a
	// recoloured circle: the shape carries the identity so the canvas stays
	// readable in grayscale, at a distance, and to anyone who does not
	// separate the blue from the indigo.
	import type { SymbolKind } from './model';

	let { kind, size = 26 }: { kind: SymbolKind; size?: number } = $props();
</script>

<svg
	width={size}
	height={size}
	viewBox="0 0 24 24"
	fill="none"
	stroke="currentColor"
	stroke-width="1.4"
	stroke-linecap="round"
	stroke-linejoin="round"
	aria-hidden="true"
>
	{#if kind === 'target'}
		<!-- Something drawn in from outside and landing on a floor line. -->
		<path d="M12 4v11" />
		<path d="M8.4 7.6 12 4l3.6 3.6" />
		<path d="M6 18h12" />
		<path d="M9 15a3 3 0 0 0 6 0" />
	{:else if kind === 'extractor'}
		<!-- A flask: something goes in, something different comes out. -->
		<path d="M9.6 3.5h4.8" />
		<path d="M10.5 3.5v5.2L6.3 16.4A2.2 2.2 0 0 0 8.2 19.8h7.6a2.2 2.2 0 0 0 1.9-3.4l-4.2-7.7V3.5" />
		<path d="M8.1 14.2h7.8" />
	{:else if kind === 'fact'}
		<!-- An open book: a claim written down, with two facing pages. -->
		<path d="M12 6.4v12.1" />
		<path d="M12 6.4C10.4 5.2 8.3 4.7 5.6 4.9a.8.8 0 0 0-.7.8v10.4c0 .5.4.8.8.8 2.5-.2 4.5.3 6.3 1.6" />
		<path d="M12 6.4c1.6-1.2 3.7-1.7 6.4-1.5.4 0 .7.4.7.8v10.4c0 .5-.4.8-.8.8-2.5-.2-4.5.3-6.3 1.6" />
	{:else if kind === 'indexer'}
		<!-- An astrolabe: a fixed ring, a moving rule, a sighted point. -->
		<circle cx="12" cy="12" r="8.2" />
		<circle cx="12" cy="12" r="3.4" />
		<path d="M6.2 17.8 17.8 6.2" />
		<circle cx="15.4" cy="8.6" r="1.15" fill="currentColor" stroke="none" />
	{:else}
		<!-- A gear: something that keeps turning while everything else runs. -->
		<circle cx="12" cy="12" r="3.3" />
		<path d="M12 3.2v2.4" />
		<path d="M12 18.4v2.4" />
		<path d="M20.8 12h-2.4" />
		<path d="M5.6 12H3.2" />
		<path d="M18.2 5.8 16.5 7.5" />
		<path d="M7.5 16.5l-1.7 1.7" />
		<path d="M18.2 18.2 16.5 16.5" />
		<path d="M7.5 7.5 5.8 5.8" />
	{/if}
</svg>
