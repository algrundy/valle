<script lang="ts">
	import SymbolGlyph from './SymbolGlyph.svelte';
	import {
		KIND_COLOR,
		KIND_LABEL,
		diagnosticsForSymbol,
		findEntry,
		type BuilderSymbol,
		type CatalogEntry,
		type Composition,
		type Diagnostic,
		type SettingValue
	} from './model';

	let {
		symbol,
		composition,
		catalog,
		diagnostics,
		onlabel,
		onannotation,
		onsetting,
		onunlink,
		onremove,
		onclose,
		onaddDownstream
	}: {
		symbol: BuilderSymbol;
		composition: Composition;
		catalog: CatalogEntry[];
		diagnostics: Diagnostic[];
		onlabel: (value: string) => void;
		onannotation: (value: string) => void;
		onsetting: (name: string, value: SettingValue) => void;
		onunlink: (linkId: string) => void;
		onremove: () => void;
		onclose: () => void;
		onaddDownstream: () => void;
	} = $props();

	let entry = $derived(findEntry(catalog, symbol.catalogRef));
	let mine = $derived(diagnosticsForSymbol(diagnostics, symbol.id));
	let labelOf = $derived(new Map(composition.symbols.map((item) => [item.id, item.label])));

	let incoming = $derived(composition.links.filter((link) => link.toSymbolId === symbol.id));
	let outgoing = $derived(composition.links.filter((link) => link.fromSymbolId === symbol.id));

	function listValue(value: SettingValue | undefined): string {
		return Array.isArray(value) ? value.join(', ') : '';
	}

	function parseList(raw: string): string[] {
		return raw
			.split(',')
			.map((item) => item.trim())
			.filter(Boolean);
	}
</script>

<aside class="inspector" style={`--ring:${KIND_COLOR[symbol.kind]}`}>
	<header>
		<span class="mark"><SymbolGlyph kind={symbol.kind} size={20} /></span>
		<span class="eyebrow">{KIND_LABEL[symbol.kind]}</span>
		<button class="dismiss" type="button" onclick={onclose} aria-label="Close inspector">✕</button>
	</header>

	<label class="field">
		<span>Name</span>
		<input value={symbol.label} oninput={(event) => onlabel(event.currentTarget.value)} />
	</label>

	<label class="field">
		<span>Caption</span>
		<input
			value={symbol.annotation}
			placeholder="Optional second line"
			oninput={(event) => onannotation(event.currentTarget.value)}
		/>
	</label>

	{#if entry}
		<p class="summary">{entry.summary}</p>
	{:else}
		<p class="summary warn">This symbol has nothing chosen to run yet.</p>
	{/if}

	{#if mine.length > 0}
		<ul class="problems">
			{#each mine as diagnostic}
				<li class={diagnostic.severity}>
					<b>{diagnostic.message}</b>
					{#if diagnostic.remedy}<small>{diagnostic.remedy}</small>{/if}
				</li>
			{/each}
		</ul>
	{/if}

	{#if entry && entry.settings.length > 0}
		<p class="section">Settings</p>
		{#each entry.settings as field (field.name)}
			<label class="field">
				<span>{field.label}{field.required ? ' *' : ''}</span>
				{#if field.kind === 'toggle'}
					<input
						type="checkbox"
						checked={Boolean(symbol.settings[field.name])}
						onchange={(event) => onsetting(field.name, event.currentTarget.checked)}
					/>
				{:else if field.kind === 'choice'}
					<select
						value={String(symbol.settings[field.name] ?? '')}
						onchange={(event) => onsetting(field.name, event.currentTarget.value)}
					>
						{#each field.choices as choice}
							<option value={choice}>{choice}</option>
						{/each}
					</select>
				{:else if field.kind === 'number'}
					<input
						type="number"
						value={Number(symbol.settings[field.name] ?? 0)}
						oninput={(event) => onsetting(field.name, Number(event.currentTarget.value))}
					/>
				{:else if field.kind === 'text_list'}
					<input
						value={listValue(symbol.settings[field.name])}
						placeholder="Comma separated"
						oninput={(event) => onsetting(field.name, parseList(event.currentTarget.value))}
					/>
				{:else}
					<input
						value={String(symbol.settings[field.name] ?? '')}
						oninput={(event) => onsetting(field.name, event.currentTarget.value)}
					/>
				{/if}
				{#if field.help}<small class="help">{field.help}</small>{/if}
			</label>
		{/each}
	{/if}

	<p class="section">Connections</p>
	<ul class="links">
		{#each incoming as link (link.id)}
			<li>
				<span class="direction in">in</span>
				<b>{labelOf.get(link.fromSymbolId) ?? link.fromSymbolId}</b>
				<button type="button" onclick={() => onunlink(link.id)} aria-label="Remove connection">
					✕
				</button>
			</li>
		{/each}
		{#each outgoing as link (link.id)}
			<li>
				<span class="direction out">out</span>
				<b>{labelOf.get(link.toSymbolId) ?? link.toSymbolId}</b>
				<button type="button" onclick={() => onunlink(link.id)} aria-label="Remove connection">
					✕
				</button>
			</li>
		{/each}
		{#if incoming.length === 0 && outgoing.length === 0}
			<li class="none">Nothing connected. Drag from the handle on the right edge.</li>
		{/if}
	</ul>

	<div class="actions">
		<button type="button" onclick={onaddDownstream}>Add downstream</button>
		<button class="danger" type="button" onclick={onremove}>Remove</button>
	</div>
</aside>

<style>
	.inspector {
		display: flex;
		flex: 0 0 288px;
		flex-direction: column;
		gap: 10px;
		overflow-y: auto;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: 14px;
		background: linear-gradient(180deg, var(--black-raised), #070b11);
	}
	header {
		display: flex;
		align-items: center;
		gap: 9px;
	}
	.mark {
		display: grid;
		place-items: center;
		width: 32px;
		height: 32px;
		border: 1px solid color-mix(in srgb, var(--ring) 60%, transparent);
		border-radius: 50%;
		color: var(--ring);
	}
	.eyebrow {
		color: var(--muted);
		font-size: 10px;
		text-transform: uppercase;
		letter-spacing: 0.12em;
	}
	.dismiss {
		margin-left: auto;
		border: 0;
		background: transparent;
		color: var(--muted);
		cursor: pointer;
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}
	.field > span {
		color: var(--muted-low);
		font-size: 10px;
		text-transform: uppercase;
		letter-spacing: 0.08em;
	}
	.field input[type='text'],
	.field input:not([type]),
	.field input[type='number'],
	.field select {
		height: 32px;
		padding: 0 9px;
		border: 1px solid var(--line);
		border-radius: 8px;
		outline: none;
		background: var(--ink);
		color: var(--text);
		font-size: 12px;
	}
	.field input:focus,
	.field select:focus {
		border-color: var(--brand-strong);
	}
	.field input[type='checkbox'] {
		width: 16px;
		height: 16px;
	}
	.help {
		color: var(--muted-low);
		font-size: 10px;
		line-height: 1.4;
	}

	.summary {
		margin: 0;
		color: var(--muted);
		font-size: 11px;
		line-height: 1.5;
	}
	.summary.warn {
		color: #f0d5a0;
	}

	.section {
		margin: 6px 0 0;
		color: var(--muted-low);
		font-size: 10px;
		text-transform: uppercase;
		letter-spacing: 0.12em;
	}

	.problems {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.problems li {
		display: flex;
		flex-direction: column;
		gap: 3px;
		padding: 8px 10px;
		margin-bottom: 6px;
		border-left: 2px solid var(--status-critical);
		border-radius: 0 8px 8px 0;
		background: rgba(208, 59, 59, 0.1);
	}
	.problems li.warning {
		border-color: var(--status-warning);
		background: rgba(250, 178, 25, 0.1);
	}
	.problems b {
		font-size: 11px;
		font-weight: 500;
	}
	.problems small {
		color: var(--muted);
		font-size: 10px;
	}

	.links {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.links li {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 6px 0;
		border-bottom: 1px solid var(--line);
		font-size: 11px;
	}
	.links li.none {
		color: var(--muted-low);
		border-bottom: 0;
		line-height: 1.5;
	}
	.links b {
		min-width: 0;
		overflow: hidden;
		font-weight: 400;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.links button {
		margin-left: auto;
		border: 0;
		background: transparent;
		color: var(--muted-low);
		cursor: pointer;
	}
	.links button:hover {
		color: #e39b9b;
	}
	.direction {
		padding: 1px 6px;
		border-radius: 20px;
		background: var(--ink);
		color: var(--muted);
		font-size: 9px;
		text-transform: uppercase;
		letter-spacing: 0.08em;
	}
	.direction.out {
		color: #9fdcff;
	}

	.actions {
		display: flex;
		gap: 8px;
		margin-top: auto;
		padding-top: 12px;
	}
	.actions button {
		flex: 1;
		height: 32px;
		border: 1px solid var(--line-strong);
		border-radius: 8px;
		background: var(--ink);
		color: inherit;
		font-size: 11px;
		cursor: pointer;
	}
	.actions button:hover {
		background: var(--ink-raised);
	}
	.actions .danger:hover {
		border-color: #74303a;
		color: #ff9aa2;
	}
</style>
