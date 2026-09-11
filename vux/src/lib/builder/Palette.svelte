<script lang="ts">
	import SymbolGlyph from './SymbolGlyph.svelte';
	import { KIND_COLOR, KIND_LABEL, SYMBOL_KINDS, type CatalogEntry, type SymbolKind } from './model';

	let {
		catalog,
		heading = 'Add to canvas',
		/** When set, only entries able to consume this exact contract are
		 *  offered — adding downstream should not present pieces that cannot
		 *  be connected. */
		mustConsume = null,
		/** When set, only entries of this kind are offered — e.g. the fact
		 *  builder only ever creates `fact` symbols. */
		kindFilter = null,
		onpick,
		ondismiss
	}: {
		catalog: CatalogEntry[];
		heading?: string;
		mustConsume?: string[] | null;
		kindFilter?: SymbolKind | null;
		onpick: (entry: CatalogEntry) => void;
		ondismiss: () => void;
	} = $props();

	let query = $state('');

	let offered = $derived(
		catalog.filter((entry) => {
			if (kindFilter && entry.kind !== kindFilter) return false;
			if (mustConsume && !entry.consumes.some((port) => mustConsume.includes(port.carries))) {
				return false;
			}
			if (!query.trim()) return true;
			const needle = query.trim().toLowerCase();
			return (
				entry.label.toLowerCase().includes(needle) ||
				entry.summary.toLowerCase().includes(needle) ||
				KIND_LABEL[entry.kind].toLowerCase().includes(needle)
			);
		})
	);

	let grouped = $derived(
		SYMBOL_KINDS.map((kind) => ({
			kind,
			entries: offered.filter((entry) => entry.kind === kind)
		})).filter((group) => group.entries.length > 0)
	);
</script>

<div class="palette" role="dialog" aria-label={heading}>
	<header>
		<h2>{heading}</h2>
		<button class="dismiss" type="button" onclick={ondismiss} aria-label="Close">✕</button>
	</header>

	<!-- svelte-ignore a11y_autofocus -->
	<input
		class="filter"
		type="search"
		placeholder="Filter"
		autofocus
		bind:value={query}
		aria-label="Filter the palette"
	/>

	{#if grouped.length === 0}
		<p class="empty">
			{mustConsume
				? 'Nothing in the palette can accept what this produces.'
				: 'Nothing matches that.'}
		</p>
	{:else}
		<div class="groups">
			{#each grouped as group (group.kind)}
				<section>
					<p class="group-label">{KIND_LABEL[group.kind]}</p>
					{#each group.entries as entry (entry.ref)}
						<button
							class="entry"
							type="button"
							disabled={!entry.available}
							title={entry.available ? entry.summary : entry.unavailableReason}
							style={`--ring:${KIND_COLOR[entry.kind]}`}
							onclick={() => onpick(entry)}
						>
							<span class="entry-mark"><SymbolGlyph kind={entry.kind} size={18} /></span>
							<span class="entry-text">
								<b>{entry.label}</b>
								<small>{entry.available ? entry.summary : entry.unavailableReason}</small>
							</span>
						</button>
					{/each}
				</section>
			{/each}
		</div>
	{/if}
</div>

<style>
	.palette {
		position: absolute;
		z-index: 20;
		top: 52px;
		left: 0;
		width: 320px;
		max-height: 440px;
		display: flex;
		flex-direction: column;
		padding: 12px;
		border: 1px solid var(--line-strong);
		border-radius: 13px;
		background: var(--ink);
		box-shadow: 0 22px 55px rgba(0, 0, 0, 0.6);
	}
	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	h2 {
		margin: 0;
		font-family: Georgia, serif;
		font-size: 14px;
		font-weight: 500;
	}
	.dismiss {
		border: 0;
		background: transparent;
		color: var(--muted);
		cursor: pointer;
	}
	.filter {
		height: 34px;
		margin: 10px 0;
		padding: 0 10px;
		border: 1px solid var(--line);
		border-radius: 8px;
		outline: none;
		background: var(--black-raised);
		color: var(--text);
		font-size: 12px;
	}
	.filter:focus {
		border-color: var(--brand-strong);
	}
	.groups {
		overflow-y: auto;
	}
	.group-label {
		margin: 8px 0 5px;
		color: var(--muted-low);
		font-size: 9.5px;
		text-transform: uppercase;
		letter-spacing: 0.12em;
	}
	.entry {
		display: flex;
		width: 100%;
		gap: 10px;
		align-items: flex-start;
		padding: 8px;
		border: 1px solid transparent;
		border-radius: 9px;
		background: transparent;
		text-align: left;
		cursor: pointer;
	}
	.entry:hover:not(:disabled) {
		border-color: color-mix(in srgb, var(--ring) 45%, transparent);
		background: var(--ink-raised);
	}
	.entry:disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}
	.entry-mark {
		display: grid;
		place-items: center;
		flex: 0 0 30px;
		height: 30px;
		border: 1px solid color-mix(in srgb, var(--ring) 55%, transparent);
		border-radius: 50%;
		color: var(--ring);
	}
	.entry-text {
		display: flex;
		min-width: 0;
		flex-direction: column;
		gap: 2px;
	}
	.entry-text b {
		font-size: 12px;
		font-weight: 500;
	}
	.entry-text small {
		color: var(--muted);
		font-size: 10px;
		line-height: 1.4;
	}
	.empty {
		margin: 6px 2px;
		color: var(--muted);
		font-size: 11px;
	}
</style>
