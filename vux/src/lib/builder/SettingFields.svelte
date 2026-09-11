<script lang="ts">
	import type { CatalogEntry, Diagnostic, SettingValue } from './model';

	let {
		entry,
		values,
		fieldDiagnostics = () => [],
		onsetting
	}: {
		entry: CatalogEntry;
		values: Record<string, SettingValue>;
		fieldDiagnostics?: (name: string) => Diagnostic[];
		/** `undefined` deletes the setting — a blank numeric field is missing,
		 *  never coerced to zero. */
		onsetting: (name: string, value: SettingValue | undefined) => void;
	} = $props();

	let revealed = $state<Set<string>>(new Set());
	function toggleReveal(name: string) {
		const next = new Set(revealed);
		if (next.has(name)) next.delete(name);
		else next.add(name);
		revealed = next;
	}

	function listValue(name: string): string[] {
		const value = values[name];
		return Array.isArray(value) ? value : [];
	}

	function setListItem(name: string, index: number, value: string) {
		const next = [...listValue(name)];
		next[index] = value;
		onsetting(name, next);
	}

	function removeListItem(name: string, index: number) {
		onsetting(
			name,
			listValue(name).filter((_, i) => i !== index)
		);
	}

	function addListItem(name: string) {
		onsetting(name, [...listValue(name), '']);
	}

	function onNumberInput(name: string, raw: string) {
		if (raw.trim() === '') {
			onsetting(name, undefined);
			return;
		}
		const parsed = Number(raw);
		if (Number.isFinite(parsed)) onsetting(name, parsed);
	}
</script>

{#each entry.settings as field (field.name)}
	<label class="field">
		<span>{field.label}{field.required ? ' *' : ''}</span>
		{#if field.kind === 'toggle'}
			<input
				type="checkbox"
				checked={Boolean(values[field.name])}
				onchange={(event) => onsetting(field.name, event.currentTarget.checked)}
			/>
		{:else if field.kind === 'choice'}
			<select
				value={String(values[field.name] ?? '')}
				onchange={(event) => onsetting(field.name, event.currentTarget.value)}
			>
				<option value="" disabled>Choose…</option>
				{#each field.choices as choice}
					<option value={choice}>{choice}</option>
				{/each}
			</select>
		{:else if field.kind === 'number'}
			<input
				type="number"
				value={values[field.name] ?? ''}
				placeholder={field.defaultValue !== null ? String(field.defaultValue) : ''}
				oninput={(event) => onNumberInput(field.name, event.currentTarget.value)}
			/>
		{:else if field.kind === 'text_list'}
			<div class="list-editor">
				{#each listValue(field.name) as item, index}
					<div class="list-row">
						<input
							value={item}
							oninput={(event) => setListItem(field.name, index, event.currentTarget.value)}
						/>
						<button
							type="button"
							onclick={() => removeListItem(field.name, index)}
							aria-label={`Remove ${field.label} item ${index + 1}`}
						>
							✕
						</button>
					</div>
				{/each}
				<button type="button" class="list-add" onclick={() => addListItem(field.name)}>+ Add</button>
			</div>
		{:else if field.sensitive}
			<div class="secret">
				<input
					type={revealed.has(field.name) ? 'text' : 'password'}
					autocomplete="off"
					value={String(values[field.name] ?? '')}
					oninput={(event) => onsetting(field.name, event.currentTarget.value)}
				/>
				<button type="button" onclick={() => toggleReveal(field.name)}>
					{revealed.has(field.name) ? 'Hide' : 'Show'}
				</button>
			</div>
		{:else}
			<input
				value={String(values[field.name] ?? '')}
				oninput={(event) => onsetting(field.name, event.currentTarget.value)}
			/>
		{/if}
		{#if field.help}<small class="help">{field.help}</small>{/if}
		{#each fieldDiagnostics(field.name) as diagnostic}
			<small class="field-problem">{diagnostic.message}</small>
		{/each}
	</label>
{/each}

<style>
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
	.field input[type='password'],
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
	.field-problem {
		color: #e39b9b;
		font-size: 10px;
		line-height: 1.4;
	}

	.secret {
		display: flex;
		gap: 6px;
	}
	.secret input {
		flex: 1;
	}
	.secret button {
		padding: 0 10px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--ink);
		color: var(--muted);
		font-size: 10px;
		cursor: pointer;
	}

	.list-editor {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
	.list-row {
		display: flex;
		gap: 6px;
	}
	.list-row input {
		flex: 1;
		height: 30px;
		padding: 0 9px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--ink);
		color: var(--text);
		font-size: 12px;
	}
	.list-row button {
		border: 0;
		background: transparent;
		color: var(--muted-low);
		cursor: pointer;
	}
	.list-row button:hover {
		color: #e39b9b;
	}
	.list-add {
		align-self: flex-start;
		border: 1px dashed var(--line-strong);
		border-radius: 8px;
		padding: 4px 10px;
		background: transparent;
		color: var(--muted);
		font-size: 10px;
		cursor: pointer;
	}
	.list-add:hover {
		background: var(--ink-raised);
	}
</style>
