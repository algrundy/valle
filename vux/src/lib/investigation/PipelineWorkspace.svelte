<script lang="ts">
	import { onMount, onDestroy } from 'svelte';
	import StudioHeader from './StudioHeader.svelte';
	import { readProfile, MAP_KEY } from './model';
	import './studio.css';
	type Step = {
		id: string;
		name: string;
		role: string;
		icon: string;
		description: string;
		setting: string;
		value: string;
		color: string;
	};
	let steps = $state<Step[]>([
		{
			id: 'source',
			name: 'Launch transfers',
			role: 'Source',
			icon: '▤',
			description: 'Start with a local evidence file and its reviewed field profile.',
			setting: 'Source file',
			value: 'launch-transfers.sample.csv',
			color: 'blue'
		},
		{
			id: 'extract',
			name: 'Read transfer rows',
			role: 'Extractor',
			icon: '≡',
			description: 'Read each row using the reviewed field types. Keep its source row number.',
			setting: 'Invalid row behavior',
			value: 'Keep for review',
			color: 'orange'
		},
		{
			id: 'dedupe',
			name: 'Resolve repeats',
			role: 'Transform',
			icon: '⧉',
			description:
				'Illustrates where repeated records would be checked before creating assertions.',
			setting: 'Record identity',
			value: 'signature + instruction index',
			color: 'orange'
		},
		{
			id: 'facts',
			name: 'Map relationships',
			role: 'Fact map',
			icon: '◇',
			description:
				'Apply the saved field bindings to create evidence-backed relationship candidates.',
			setting: 'Fact map',
			value: 'Transfer relationship',
			color: 'indigo'
		},
		{
			id: 'index',
			name: 'Make searchable',
			role: 'Search index',
			icon: '⌕',
			description:
				'Preview the final handoff to searchable records and an explorable relationship map.',
			setting: 'Index',
			value: 'Launch investigation',
			color: 'coral'
		}
	]);
	let selected = $state('source');
	let name = $state('YZY · launch window');
	let message = $state('');
	let run = $state(-1);
	let running = $state(false);
	let complete = $state(false);
	let fail = $state(false);
	let failed = $state(false);
	let rows = $state(24);
	let mappingLabel = $state('Default sample bindings');
	let events = $state<string[]>([]);
	let timer: ReturnType<typeof setInterval> | undefined;
	let active = $derived(steps.find((s) => s.id === selected)!);
	onMount(() => {
		const p = readProfile();
		if (p) {
			steps[0].value = p.name;
			rows = p.rows.length;
		}
		try {
			const m = JSON.parse(localStorage.getItem(MAP_KEY) ?? 'null');
			if (m && (!p || m.source === p.name)) mappingLabel = 'Locally saved field bindings';
			const saved = JSON.parse(localStorage.getItem('vux.investigation.pipeline.v1') ?? 'null');
			if (saved && typeof saved.name === 'string' && Array.isArray(saved.steps)) {
				name = saved.name;
				steps = steps.map((s) => ({
					...s,
					value:
						s.id === 'source' && p
							? p.name
							: (saved.steps.find((v: Step) => v.id === s.id && typeof v.value === 'string')
									?.value ?? s.value)
				}));
			}
		} catch {
			/* Keep defaults. */
		}
	});
	onDestroy(() => clearInterval(timer));
	function simulate() {
		clearInterval(timer);
		run = 0;
		running = true;
		complete = false;
		failed = false;
		events = ['Preview started · synthetic execution'];
		selected = 'source';
		message = '';
		timer = setInterval(() => {
			if (fail && run === 2) {
				failed = true;
				running = false;
				events = [
					...events,
					'Resolve repeats: missing instruction index. Sample failure injected.'
				];
				message =
					'Preview paused at Resolve repeats. Turn off the simulated failure and try again.';
				clearInterval(timer);
				return;
			}
			events = [...events, `${steps[run].name} · simulated ${rows} rows`];
			if (run === steps.length - 1) {
				running = false;
				complete = true;
				clearInterval(timer);
				message = 'Preview complete. Explore the separate synthetic results fixture.';
			} else {
				run++;
				selected = steps[run].id;
			}
		}, 650);
	}
	function cancel() {
		clearInterval(timer);
		running = false;
		complete = false;
		run = -1;
		events = [...events, 'Preview stopped by you.'];
		message = 'Preview stopped.';
	}
	function save() {
		try {
			localStorage.setItem('vux.investigation.pipeline.v1', JSON.stringify({ name, steps }));
			message = 'Draft saved in this browser.';
		} catch {
			message = 'Could not save this draft. Browser storage is unavailable.';
		}
	}
</script>

<svelte:head><title>Pipeline · vux</title></svelte:head>
<main class="studio">
	<StudioHeader
		section="Pipeline"
		title="From a file to a finding."
		subtitle="A small, inspectable pipeline. See what each step receives and what it passes on."
	/>
	<div class="studio-content">
		<div class="pipeline-top">
			<div>
				<label class="studio-eyebrow" for="pipeline-name">PIPELINE NAME</label><input
					id="pipeline-name"
					bind:value={name}
					aria-label="Pipeline name"
				/>
			</div>
			<div class="actions">
				<button onclick={save}>Save draft</button>{#if running}<button onclick={cancel}
						>Stop preview</button
					>{:else}<button class="primary" onclick={simulate}>▷ Run sample preview</button>{/if}
			</div>
		</div>
		<div class="pipeline-canvas dot-grid">
			<div class="pipeline-caption">
				<span class="tag">LOCAL FILE → SEARCHABLE EVIDENCE</span><span>5 connected steps</span>
			</div>
			<div class="pipeline-track">
				{#each steps as step, i}<button
						class="pipeline-node {step.color}"
						class:selected={selected === step.id}
						class:done={complete || run > i}
						class:failed={failed && run === i}
						onclick={() => (selected = step.id)}
						><div class="node-top">
							<span>{step.icon}</span><small
								>{complete || run > i
									? '✓'
									: running && run === i
										? '◌'
										: failed && run === i
											? '!'
											: String(i + 1).padStart(2, '0')}</small
							>
						</div>
						<span class="node-role">{step.role}</span><b>{step.name}</b><small
							>{running && run === i
								? 'Previewing…'
								: complete || run > i
									? 'Sample passed'
									: failed && run === i
										? 'Needs review'
										: 'Configured'}</small
						></button
					>{#if i < steps.length - 1}<span class="connector">→</span>{/if}{/each}
			</div>
			<div class="pipeline-hint">Select a step to inspect its settings and evidence handoff.</div>
		</div>
		<div class="pipeline-details">
			<section class="studio-card">
				<div class="detail-title">
					<span class="step-number">{steps.findIndex((s) => s.id === selected) + 1}</span>
					<div>
						<span class="studio-eyebrow">{active.role}</span>
						<h2>{active.name}</h2>
					</div>
				</div>
				<p class="muted">{active.description}</p>
				<label class="field-stack"
					>{active.setting}<input bind:value={active.value} disabled={running} /></label
				>
				<div class="handoff">
					<div>
						<span>RECEIVES</span>
						<p>
							{selected === 'source'
								? 'Local file + profile'
								: selected === 'index'
									? 'Mapped assertions'
									: 'Rows with source references'}
						</p>
					</div>
					<span>→</span>
					<div>
						<span>PASSES ON</span>
						<p>
							{selected === 'index'
								? 'Searchable records'
								: selected === 'facts'
									? 'Mapped assertions'
									: 'Rows with source references'}
						</p>
					</div>
				</div>
				{#if selected === 'source'}<a href="/upload">Review source profile ↗</a
					>{:else if selected === 'facts'}<a href="/facts">Edit fact map ↗</a
					>{:else if selected === 'index'}<a href="/search">Explore sample results ↗</a>{/if}
			</section>
			<section class="studio-card">
				<div class="section-title">
					<div>
						<span class="studio-eyebrow">EXECUTION PREVIEW</span>
						<h2>
							{failed
								? 'A useful failure.'
								: complete
									? 'Ready to explore.'
									: 'Watch the handoffs.'}
						</h2>
					</div>
					<span class="tag">Simulation</span>
				</div>
				<p class="note">
					This playback illustrates progress and failure states. It does not execute services,
					deduplicate records, or build an index.
				</p>
				<div class="run-log" aria-live="polite">
					{#if !events.length}<p>
							Run the sample to see each stage report back.
						</p>{:else}{#each events as event, i}<div>
								<span>{String(i + 1).padStart(2, '0')}</span>{event}
							</div>{/each}{/if}
				</div>
				<label class="select-row"
					><input type="checkbox" bind:checked={fail} disabled={running} />Simulate a missing
					identity field</label
				>{#if complete}<a class="button-link primary" href="/search">Explore sample results →</a
					>{/if}
			</section>
		</div>
		<div class="bottom-bar">
			<span class="status-line" role="status"
				>{message || `${rows} preview rows · ${mappingLabel}`}</span
			><a href="/build/dozer/yzy-launch">Open full pipeline composer ↗</a>
		</div>
	</div>
</main>

<style>
	.pipeline-top {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 20px;
		margin-bottom: 20px;
	}
	.pipeline-top > div:first-child {
		display: flex;
		flex-direction: column;
		gap: 7px;
	}
	.pipeline-top input {
		font:
			22px Georgia,
			serif;
		min-width: 280px;
		border-color: transparent;
		background: transparent;
		padding: 0;
	}
	.pipeline-top input:focus {
		padding: 7px;
		border-color: var(--line-strong);
	}
	.pipeline-canvas {
		border: 1px solid var(--line);
		border-radius: 10px;
		padding: 20px 24px;
		overflow: auto;
	}
	.pipeline-caption {
		display: flex;
		align-items: center;
		justify-content: space-between;
		font-size: 10px;
		color: var(--muted);
	}
	.pipeline-track {
		display: flex;
		align-items: center;
		justify-content: center;
		min-width: 850px;
		padding: 60px 0 50px;
	}
	.studio .pipeline-node {
		width: 157px;
		min-height: 150px;
		padding: 15px;
		flex-shrink: 0;
		display: flex;
		align-items: flex-start;
		flex-direction: column;
		text-align: left;
		background: linear-gradient(155deg, #12283a, #0b131e);
		border-color: #315b7a;
		border-radius: 10px;
		gap: 10px;
		position: relative;
	}
	.pipeline-node .node-top {
		display: flex;
		justify-content: space-between;
		align-items: center;
		width: 100%;
	}
	.node-top > span {
		font-size: 24px;
		color: #8ebee4;
	}
	.node-top small {
		font: 10px monospace;
		color: var(--muted);
	}
	.node-role {
		font-size: 8px;
		text-transform: uppercase;
		letter-spacing: 0.12em;
		color: #91b7d4;
	}
	.pipeline-node b {
		font-size: 12px;
		font-weight: 500;
	}
	.pipeline-node > small {
		font-size: 10px;
		color: var(--muted);
	}
	.studio .pipeline-node.orange {
		background: linear-gradient(155deg, #2d2319, #12171d);
		border-color: #755331;
	}
	.pipeline-node.orange .node-top > span,
	.pipeline-node.orange .node-role {
		color: #e6ab70;
	}
	.studio .pipeline-node.indigo {
		background: linear-gradient(155deg, #242c4d, #101621);
		border-color: #4c5e9b;
	}
	.pipeline-node.indigo .node-top > span,
	.pipeline-node.indigo .node-role {
		color: #adb7ff;
	}
	.studio .pipeline-node.coral {
		background: linear-gradient(155deg, #30202b, #12151f);
		border-color: #724151;
	}
	.pipeline-node.coral .node-top > span,
	.pipeline-node.coral .node-role {
		color: #e79caa;
	}
	.studio .pipeline-node.selected {
		outline: 2px solid #9aaaff;
		outline-offset: 4px;
	}
	.studio .pipeline-node.done .node-top small {
		color: #8cceb2;
	}
	.studio .pipeline-node.failed {
		border-color: #ef6375;
	}
	.connector {
		color: #526c83;
		padding: 0 8px;
		font-size: 20px;
	}
	.pipeline-hint {
		font-size: 10px;
		color: var(--muted);
	}
	.pipeline-details {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 20px;
		margin-top: 22px;
	}
	.detail-title {
		display: flex;
		gap: 14px;
		align-items: center;
	}
	.detail-title h2 {
		margin-bottom: 0;
	}
	.handoff {
		display: flex;
		align-items: center;
		gap: 15px;
		margin: 23px 0;
		padding: 17px 0;
		border-top: 1px solid var(--line);
		border-bottom: 1px solid var(--line);
	}
	.handoff div {
		flex: 1;
	}
	.handoff div > span {
		font-size: 8px;
		letter-spacing: 0.1em;
		color: var(--muted);
	}
	.handoff p {
		font-size: 11px;
		line-height: 1.6;
	}
	.handoff > span {
		color: #809bb9;
	}
	.pipeline-details a {
		font-size: 11px;
	}
	.section-title {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	.run-log {
		background: var(--black);
		border: 1px solid var(--line);
		border-radius: 7px;
		padding: 14px;
		min-height: 130px;
		margin: 18px 0;
		font:
			10px ui-monospace,
			monospace;
		line-height: 1.8;
		color: #adbed0;
	}
	.run-log > div {
		display: flex;
		gap: 10px;
		padding: 4px 0;
	}
	.run-log > div > span {
		color: var(--muted-low);
	}
	.run-log p {
		color: var(--muted);
	}
	.pipeline-details .button-link {
		margin-top: 17px;
	}
	@media (max-width: 900px) {
		.pipeline-details {
			grid-template-columns: 1fr;
		}
		.pipeline-top {
			flex-wrap: wrap;
		}
		.pipeline-canvas {
			padding: 17px;
		}
		.pipeline-track {
			justify-content: flex-start;
		}
		.bottom-bar a {
			font-size: 11px;
		}
	}
</style>
