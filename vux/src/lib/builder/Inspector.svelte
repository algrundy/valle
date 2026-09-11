<script lang="ts">
	import Palette from './Palette.svelte';
	import SettingFields from './SettingFields.svelte';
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
		type SettingField,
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
		onreplace,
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
		/** `undefined` deletes the setting — a blank numeric field is missing,
		 *  never coerced to zero. */
		onsetting: (name: string, value: SettingValue | undefined) => void;
		onreplace: (entry: CatalogEntry, settings: Record<string, SettingValue>) => void;
		onunlink: (linkId: string) => void;
		onremove: () => void;
		onclose: () => void;
		onaddDownstream: () => void;
	} = $props();

	let entry = $derived(findEntry(catalog, symbol.catalogRef));
	let mine = $derived(diagnosticsForSymbol(diagnostics, symbol.id));
	let symbolLevelProblems = $derived(mine.filter((d) => d.anchor.kind !== 'setting'));
	let labelOf = $derived(new Map(composition.symbols.map((item) => [item.id, item.label])));

	let incoming = $derived(composition.links.filter((link) => link.toSymbolId === symbol.id));
	let outgoing = $derived(composition.links.filter((link) => link.fromSymbolId === symbol.id));

	function fieldProblems(name: string): Diagnostic[] {
		return mine.filter((d) => d.anchor.kind === 'setting' && d.anchor.settingName === name);
	}

	// ---------------------------------------------------------------------
	// Change component
	// ---------------------------------------------------------------------

	let showReplacePicker = $state(false);
	let replaceCandidate = $state<CatalogEntry | null>(null);

	function mergedSettingsFor(newEntry: CatalogEntry): {
		settings: Record<string, SettingValue>;
		discarded: SettingField[];
	} {
		const next: Record<string, SettingValue> = {};
		for (const field of newEntry.settings) {
			const stillDeclared = entry?.settings.some(
				(old) => old.name === field.name && old.kind === field.kind
			);
			const oldValue = symbol.settings[field.name];
			if (stillDeclared && oldValue !== undefined) {
				next[field.name] = oldValue;
			} else if (field.defaultValue !== null && field.defaultValue !== undefined) {
				next[field.name] = field.defaultValue;
			}
		}
		const discarded = (entry?.settings ?? []).filter((field) => {
			const stillDeclared = newEntry.settings.some(
				(fresh) => fresh.name === field.name && fresh.kind === field.kind
			);
			return !stillDeclared && symbol.settings[field.name] !== undefined;
		});
		return { settings: next, discarded };
	}

	function requestReplace(newEntry: CatalogEntry) {
		showReplacePicker = false;
		const preview = mergedSettingsFor(newEntry);
		if (preview.discarded.length === 0) {
			onreplace(newEntry, preview.settings);
		} else {
			replaceCandidate = newEntry;
		}
	}

	let replacePreview = $derived(replaceCandidate ? mergedSettingsFor(replaceCandidate) : null);

	function confirmReplace() {
		if (!replaceCandidate || !replacePreview) return;
		onreplace(replaceCandidate, replacePreview.settings);
		replaceCandidate = null;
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
		<p class="meta">
			v{entry.version || '—'}
			{#if entry.tags.length > 0}
				· {entry.tags.join(', ')}
			{/if}
		</p>
	{:else}
		<p class="summary warn">This symbol has nothing chosen to run yet.</p>
	{/if}

	{#if entry && symbol.kind === 'fact'}
		<div class="fact-preview">
			<p class="section">Fact preview</p>
			<p class="fact-name"><b>{symbol.label}</b></p>
			{#if entry.consumes.length > 0}
				<p class="fact-contracts">
					<span>Accepts</span>
					{entry.consumes.map((port) => port.carries).join(', ')}
				</p>
			{/if}
			{#if entry.produces.length > 0}
				<p class="fact-contracts">
					<span>Emits</span>
					{entry.produces.map((port) => port.carries).join(', ')}
				</p>
			{/if}
		</div>
	{/if}

	{#if symbolLevelProblems.length > 0}
		<ul class="problems">
			{#each symbolLevelProblems as diagnostic}
				<li class={diagnostic.severity}>
					<b>{diagnostic.message}</b>
					{#if diagnostic.remedy}<small>{diagnostic.remedy}</small>{/if}
				</li>
			{/each}
		</ul>
	{/if}

	{#if entry}
		<div class="tool-anchor">
			<button type="button" onclick={() => (showReplacePicker = !showReplacePicker)}>
				⇄ Change component
			</button>
			{#if showReplacePicker}
				<Palette
					{catalog}
					heading="Change component"
					kindFilter={symbol.kind}
					onpick={requestReplace}
					ondismiss={() => (showReplacePicker = false)}
				/>
			{/if}
		</div>

		{#if replaceCandidate && replacePreview}
			<div class="confirm" role="alertdialog" aria-label="Confirm component change">
				<p>
					Switching to <b>{replaceCandidate.label}</b> discards
					{replacePreview.discarded.length}
					setting{replacePreview.discarded.length === 1 ? '' : 's'} this component doesn't declare:
				</p>
				<ul>
					{#each replacePreview.discarded as field}
						<li>{field.label}</li>
					{/each}
				</ul>
				<div class="confirm-actions">
					<button type="button" onclick={confirmReplace}>Switch anyway</button>
					<button type="button" onclick={() => (replaceCandidate = null)}>Cancel</button>
				</div>
			</div>
		{/if}
	{/if}

	{#if entry && entry.settings.length > 0}
		<p class="section">Settings</p>
		<SettingFields {entry} values={symbol.settings} fieldDiagnostics={fieldProblems} {onsetting} />
	{/if}

	<p class="section">Connections</p>
	<ul class="links">
		{#each incoming as link (link.id)}
			<li>
				<span class="direction in">in</span>
				<b>{labelOf.get(link.fromSymbolId) ?? link.fromSymbolId}</b>
				<small class="port-name">{link.toPort}</small>
				<button type="button" onclick={() => onunlink(link.id)} aria-label="Remove connection">
					✕
				</button>
			</li>
		{/each}
		{#each outgoing as link (link.id)}
			<li>
				<span class="direction out">out</span>
				<b>{labelOf.get(link.toSymbolId) ?? link.toSymbolId}</b>
				<small class="port-name">{link.fromPort}</small>
				<button type="button" onclick={() => onunlink(link.id)} aria-label="Remove connection">
					✕
				</button>
			</li>
		{/each}
		{#if incoming.length === 0 && outgoing.length === 0}
			<li class="none">Nothing connected. Drag from a port on the ring's edge.</li>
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
	.field input:not([type]) {
		height: 32px;
		padding: 0 9px;
		border: 1px solid var(--line);
		border-radius: 8px;
		outline: none;
		background: var(--ink);
		color: var(--text);
		font-size: 12px;
	}
	.field input:focus {
		border-color: var(--brand-strong);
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
	.fact-preview {
		padding: 9px 10px;
		border: 1px solid var(--line);
		border-radius: 9px;
		background: var(--ink);
	}
	.fact-name {
		margin: 0 0 4px;
		font-size: 12px;
	}
	.fact-contracts {
		margin: 0;
		color: var(--muted);
		font-size: 10.5px;
		font-family: ui-monospace, monospace;
	}
	.fact-contracts span {
		margin-right: 5px;
		color: var(--muted-low);
		font-family: inherit;
		text-transform: uppercase;
		letter-spacing: 0.06em;
	}
	.meta {
		margin: 0;
		color: var(--muted-low);
		font-size: 10px;
	}

	.tool-anchor {
		position: relative;
	}
	.tool-anchor > button {
		width: 100%;
		height: 30px;
		border: 1px solid var(--line-strong);
		border-radius: 8px;
		background: var(--ink);
		color: inherit;
		font-size: 11px;
		cursor: pointer;
	}
	.tool-anchor > button:hover {
		background: var(--ink-raised);
	}

	.confirm {
		padding: 10px;
		border: 1px solid color-mix(in srgb, var(--status-warning) 50%, var(--line));
		border-radius: 9px;
		background: rgba(250, 178, 25, 0.08);
		font-size: 11px;
	}
	.confirm p {
		margin: 0 0 6px;
	}
	.confirm ul {
		margin: 0 0 8px;
		padding-left: 16px;
	}
	.confirm-actions {
		display: flex;
		gap: 6px;
	}
	.confirm-actions button {
		height: 28px;
		padding: 0 10px;
		border: 1px solid var(--line-strong);
		border-radius: 7px;
		background: var(--ink);
		color: inherit;
		font-size: 10.5px;
		cursor: pointer;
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
	.links .port-name {
		color: var(--muted-low);
		font-size: 9.5px;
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
