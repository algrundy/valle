<script lang="ts">
	import { onMount } from 'svelte';
	import StudioHeader from './StudioHeader.svelte';
	import { inferProfile, readProfile, sampleCsv, MAP_KEY, type Profile } from './model';
	import './studio.css';
	type Mapping = {
		subject: string;
		predicate: string;
		object: string;
		amount: string;
		timestamp: string;
		evidence: string;
		kind: string;
	};
	let profile = $state<Profile>(
		inferProfile('launch-transfers.sample.csv', sampleCsv, ',', true, true)
	);
	let mapping = $state<Mapping>({
		subject: 'from',
		predicate: 'transferred to',
		object: 'to',
		amount: 'amount',
		timestamp: 'timestamp',
		evidence: 'signature',
		kind: 'Relationship'
	});
	let selected = $state<keyof Mapping>('subject');
	let preview = $state(false);
	let message = $state('');
	let error = $state('');
	let saved = $state(false);
	let fields = $derived(profile.headers.filter((_, i) => profile.included[i]));
	const positions: {
		key: keyof Mapping;
		label: string;
		icon: string;
		x: number;
		y: number;
		accent: string;
	}[] = [
		{ key: 'subject', label: 'Subject', icon: '◇', x: 19, y: 43, accent: 'blue' },
		{ key: 'predicate', label: 'Relationship', icon: '→', x: 50, y: 43, accent: 'indigo' },
		{ key: 'object', label: 'Object', icon: '◇', x: 81, y: 43, accent: 'blue' },
		{ key: 'amount', label: 'Amount', icon: '#', x: 28, y: 77, accent: 'orange' },
		{ key: 'timestamp', label: 'Observed at', icon: '◷', x: 70, y: 77, accent: 'orange' },
		{ key: 'evidence', label: 'Evidence pointer', icon: '▤', x: 50, y: 13, accent: 'coral' }
	];
	onMount(() => {
		const stored = readProfile();
		if (stored) {
			profile = stored;
			const available = stored.headers.filter((_, i) => stored.included[i]);
			for (const key of ['subject', 'object', 'amount', 'timestamp', 'evidence'] as const)
				if (!available.includes(mapping[key])) mapping[key] = '';
		}
		try {
			const raw = JSON.parse(localStorage.getItem(MAP_KEY) ?? 'null');
			if (
				raw?.source === profile.name &&
				raw.mapping &&
				Object.keys(mapping).every((k) => typeof raw.mapping[k] === 'string')
			) {
				mapping = raw.mapping;
				saved = true;
			}
		} catch {
			/* Fresh sample remains usable. */
		}
	});
	function value(field: string, row = profile.rows[0]) {
		return row?.[profile.headers.indexOf(field)] || 'Unmapped';
	}
	function validate() {
		const missing = ['subject', 'object', 'evidence'].filter(
			(key) => !fields.includes(mapping[key as keyof Mapping])
		);
		if (missing.length) {
			error = `Choose source fields for ${missing.join(', ')}.`;
			return false;
		}
		if (!mapping.predicate.trim()) {
			error = 'Give this relationship a name.';
			return false;
		}
		for (const key of ['amount', 'timestamp'] as const)
			if (mapping[key] && !fields.includes(mapping[key])) {
				error = `Choose an available field for ${key}.`;
				return false;
			}
		error = '';
		return true;
	}
	function save() {
		if (!validate()) return;
		try {
			localStorage.setItem(MAP_KEY, JSON.stringify({ source: profile.name, mapping }));
			saved = true;
			message = 'Fact map saved locally. The pipeline preview will use these bindings.';
		} catch {
			error = 'Could not save the map in this browser.';
		}
	}
	function update(field: string) {
		mapping[selected] = field;
		saved = false;
	}
</script>

<svelte:head><title>Fact map · vux</title></svelte:head>
<main class="studio">
	<StudioHeader
		section="Fact map"
		title="Give the evidence meaning."
		subtitle="Connect source fields to an assertion. Keep the original record one click away."
	/>
	<div class="fact-toolbar">
		<div>
			<b>Transfer relationship</b><span class="tag">{saved ? 'Saved locally' : 'Draft'}</span>
		</div>
		<div class="actions">
			<div class="tabs">
				<button class:active={!preview} onclick={() => (preview = false)}>Blueprint</button><button
					class:active={preview}
					onclick={() => {
						if (validate()) preview = true;
					}}>Row preview</button
				>
			</div>
			<button onclick={save}>Save map</button><a class="button-link primary" href="/build"
				>Open pipeline →</a
			>
		</div>
	</div>
	{#if error}<p class="notice error" role="alert">{error}</p>{/if}
	<div class="fact-layout">
		<aside class="field-library">
			<span class="studio-eyebrow">SOURCE FIELDS</span>
			<h3>{profile.name}</h3>
			<span class="tag">{profile.synthetic ? 'Synthetic sample' : 'Local file preview'}</span>
			<p class="note">Select a slot on the map, then choose a field below.</p>
			{#each fields as field}<button
					class="source-field"
					disabled={selected === 'predicate' || selected === 'kind'}
					onclick={() => update(field)}
					><span>{profile.types[profile.headers.indexOf(field)] === 'Number' ? '#' : '≡'}</span>
					<div><b>{field}</b><small>{value(field)}</small></div>
					<span>↗</span></button
				>{/each}<a href="/upload">← Review field profile</a>
		</aside>
		<section class="fact-stage dot-grid" aria-label="Fact mapping canvas">
			{#if !preview}<div class="stage-label">
					<span class="tag">RELATIONSHIP MAP</span>
					<p>Click a slot to edit its binding.</p>
				</div>
				<svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"
					><path d="M19 43 H81 M50 13 V43 M28 77 Q28 55 50 43 M70 77 Q70 55 50 43" /></svg
				>{#each positions as pos}<button
						class="fact-slot {pos.accent}"
						class:selected={selected === pos.key}
						style:left={`${pos.x}%`}
						style:top={`${pos.y}%`}
						onclick={() => (selected = pos.key)}
						aria-pressed={selected === pos.key}
						><span>{pos.icon} {pos.label}</span><b>{mapping[pos.key] || 'Choose a field'}</b><small
							>{pos.key === 'predicate' ? mapping.kind : value(mapping[pos.key])}</small
						></button
					>{/each}
			{:else}<div class="row-preview">
					<span class="studio-eyebrow">ASSERTION PREVIEW · FIRST 5 ROWS</span>
					<h2>What this map would say</h2>
					<p class="note">
						These assertions describe the supplied rows. They do not verify ownership or intent.
					</p>
					{#each profile.rows.slice(0, 5) as row, i}<article>
							<span class="tag">ROW {i + 1}</span>
							<p>
								<b>{value(mapping.subject, row)}</b> <em>{mapping.predicate}</em>
								<b>{value(mapping.object, row)}</b>
							</p>
							<small
								>{mapping.amount ? value(mapping.amount, row) + ' units · ' : ''}{mapping.timestamp
									? value(mapping.timestamp, row)
									: ''}</small
							>
							<footer>▤ {mapping.evidence}: {value(mapping.evidence, row)}</footer>
						</article>{/each}
				</div>{/if}
		</section>
		<aside class="mapping-inspector">
			<span class="studio-eyebrow">EDIT BINDING</span>
			<h2>{positions.find((p) => p.key === selected)?.label ?? 'Fact kind'}</h2>
			<p class="note">
				{selected === 'evidence'
					? 'Keep the source identifier attached to every assertion for later review.'
					: 'Choose how this part of the assertion is produced from a source row.'}
			</p>
			{#if selected === 'predicate'}<label class="field-stack"
					>Relationship name<input
						bind:value={mapping.predicate}
						oninput={() => (saved = false)}
					/></label
				><label class="field-stack"
					>Fact category<select bind:value={mapping.kind} onchange={() => (saved = false)}
						><option>Relationship</option><option>Evidence</option><option>Derived</option></select
					></label
				>{#if mapping.kind === 'Derived'}<p class="notice">
						This preview labels the assertion as derived. Calculation rules are not evaluated here.
					</p>{/if}
			{:else}<label class="field-stack"
					>Source field<select
						value={mapping[selected]}
						onchange={(e) => update(e.currentTarget.value)}
						><option value="">Choose a field</option>{#each fields as field}<option>{field}</option
							>{/each}</select
					></label
				>
				<div class="binding-sample">
					<span class="studio-eyebrow">FIRST ROW</span>
					<p>{value(mapping[selected])}</p>
				</div>{/if}
			<div class="rule"></div>
			<h3>Evidence stays attached</h3>
			<p class="note">
				Source file → source row → field mapping → assertion. The original value remains available
				when you inspect a result.
			</p>
			<a href="/facts/dozer" class="small">Open advanced blueprint study ↗</a>
		</aside>
	</div>
	<footer class="fact-footer">
		<span role="status"
			>{message ||
				`${fields.length} available fields · ${profile.rows.length} preview rows · edits stay local`}</span
		><span>DESIGN PREVIEW</span>
	</footer>
</main>

<style>
	.fact-toolbar {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 15px;
		padding: 16px 24px;
		border-bottom: 1px solid var(--line);
	}
	.fact-toolbar > div:first-child {
		display: flex;
		gap: 12px;
		align-items: center;
	}
	.fact-toolbar b {
		font-weight: 500;
	}
	.fact-layout {
		display: grid;
		grid-template-columns: 215px minmax(400px, 1fr) 245px;
		min-height: 620px;
	}
	.field-library,
	.mapping-inspector {
		background: var(--black-raised);
		padding: 24px 18px;
	}
	.field-library {
		border-right: 1px solid var(--line);
	}
	.field-library h3 {
		margin: 13px 0;
		overflow-wrap: anywhere;
		line-height: 1.6;
	}
	.field-library > a {
		display: block;
		font-size: 11px;
		margin-top: 25px;
	}
	.studio .source-field {
		display: flex;
		justify-content: flex-start;
		padding: 13px 0;
		gap: 10px;
		border: 0;
		border-bottom: 1px solid var(--line);
		border-radius: 0;
		background: transparent;
		text-align: left;
		width: 100%;
	}
	.source-field > span:first-child {
		width: 24px;
		height: 26px;
		display: grid;
		place-items: center;
		color: #91b9df;
		background: #15273a;
		border-radius: 4px;
	}
	.source-field div {
		flex: 1;
		min-width: 0;
	}
	.source-field b,
	.source-field small {
		display: block;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.source-field b {
		font-size: 11px;
		font-weight: 500;
	}
	.source-field small {
		font-size: 10px;
		color: var(--muted);
		margin-top: 5px;
	}
	.fact-stage {
		position: relative;
		min-width: 0;
		min-height: 620px;
	}
	.fact-stage > svg {
		position: absolute;
		width: 100%;
		height: 100%;
		inset: 0;
		pointer-events: none;
	}
	.fact-stage path {
		fill: none;
		stroke: #38516b;
		stroke-width: 0.22;
	}
	.stage-label {
		position: absolute;
		left: 20px;
		top: 20px;
	}
	.stage-label p {
		font-size: 10px;
		color: var(--muted);
	}
	.studio .fact-slot {
		position: absolute;
		transform: translate(-50%, -50%);
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		text-align: left;
		padding: 13px;
		width: 150px;
		gap: 9px;
		background: #0c1723;
		border: 1px solid #315777;
		box-shadow: 0 8px 25px #0005;
	}
	.fact-slot > span {
		color: #a4ccea;
		font-size: 10px;
	}
	.fact-slot b {
		font-size: 12px;
		max-width: 125px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-weight: 500;
	}
	.fact-slot small {
		font-size: 9px;
		color: var(--muted);
		max-width: 125px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.studio .fact-slot.orange {
		border-color: #775030;
		background: #211b15;
	}
	.fact-slot.orange > span {
		color: #eab579;
	}
	.studio .fact-slot.indigo {
		border-color: #4e5ba1;
		background: #171d32;
	}
	.fact-slot.indigo > span {
		color: #b3bbff;
	}
	.studio .fact-slot.coral {
		border-color: #713d4c;
		background: #211721;
	}
	.fact-slot.coral > span {
		color: #eda6b6;
	}
	.studio .fact-slot.selected {
		box-shadow: 0 0 0 3px #6076ff25;
		border-color: #9aabff;
	}
	.mapping-inspector {
		border-left: 1px solid var(--line);
	}
	.mapping-inspector label {
		margin: 18px 0;
	}
	.binding-sample {
		border: 1px solid var(--line);
		border-radius: 7px;
		padding: 14px;
		margin-top: 20px;
	}
	.binding-sample p {
		font: 11px monospace;
		overflow-wrap: anywhere;
		margin-bottom: 0;
		color: #a6c4df;
	}
	.row-preview {
		padding: 25px;
	}
	.row-preview article {
		padding: 16px;
		margin-top: 14px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: #0c1622;
	}
	.row-preview article p {
		line-height: 1.8;
	}
	.row-preview article b {
		font-weight: 500;
	}
	.row-preview em {
		font-style: normal;
		color: #a5b2ff;
	}
	.row-preview article small {
		color: var(--muted);
		font-size: 11px;
	}
	.row-preview article footer {
		margin-top: 12px;
		padding-top: 10px;
		border-top: 1px solid var(--line);
		font: 10px monospace;
		color: #d4aa7d;
		overflow-wrap: anywhere;
	}
	.fact-footer {
		display: flex;
		justify-content: space-between;
		gap: 20px;
		padding: 14px 22px;
		border-top: 1px solid var(--line);
		font-size: 10px;
		color: var(--muted);
	}
	.fact-footer > span:last-child {
		color: #bd986e;
		letter-spacing: 0.1em;
	}
	@media (max-width: 1250px) {
		.fact-layout {
			grid-template-columns: 180px minmax(350px, 1fr);
		}
		.mapping-inspector {
			grid-column: 1/-1;
			border-top: 1px solid var(--line);
			border-left: 0;
		}
		.mapping-inspector label {
			max-width: 400px;
		}
		.fact-slot {
			max-width: 125px;
		}
		.fact-slot b,
		.fact-slot small {
			max-width: 98px;
		}
		.stage-label p {
			display: none;
		}
	}
	@media (max-width: 760px) {
		.fact-layout {
			grid-template-columns: 1fr;
		}
		.field-library {
			display: flex;
			gap: 10px;
			overflow: auto;
			align-items: center;
			padding: 15px;
		}
		.field-library > h3,
		.field-library > p,
		.field-library > .tag,
		.field-library > a {
			display: none;
		}
		.studio .source-field {
			width: 145px;
			flex-shrink: 0;
		}
		.fact-stage {
			min-height: 540px;
		}
		.fact-toolbar {
			flex-direction: column;
			align-items: flex-start;
			padding: 16px;
		}
		.studio .fact-slot {
			width: 105px;
			padding: 10px;
			max-width: 105px;
		}
		.fact-slot b,
		.fact-slot small {
			max-width: 85px;
		}
		.stage-label {
			top: 22px;
			left: 10px;
		}
		.stage-label > .tag {
			font-size: 8px;
		}
	}
</style>
