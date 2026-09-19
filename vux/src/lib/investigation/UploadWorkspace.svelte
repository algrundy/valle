<script lang="ts">
	import { onMount } from 'svelte';
	import StudioHeader from './StudioHeader.svelte';
	import { inferProfile, readProfile, sampleCsv, PROFILE_KEY, type Profile } from './model';
	import './studio.css';
	let profile = $state<Profile | null>(null);
	let raw = $state('');
	let filename = $state('');
	let synthetic = $state(false);
	let delimiter = $state(',');
	let hasHeader = $state(true);
	let dragging = $state(false);
	let error = $state('');
	let message = $state('');
	let busy = $state(false);
	let saved = $state(false);
	let input: HTMLInputElement;
	onMount(() => {
		profile = readProfile();
		if (profile) {
			filename = profile.name;
			saved = true;
			message = 'Restored your locally saved sample profile.';
		}
	});
	function infer() {
		try {
			profile = inferProfile(filename, raw, delimiter, hasHeader, synthetic);
			error = '';
			saved = false;
			message = `Inspected ${profile.rows.length} rows. Review the suggested field types below.`;
		} catch (e) {
			error = e instanceof Error ? e.message : 'Could not inspect this file.';
		}
	}
	async function loadFile(file?: File) {
		if (!file) return;
		error = '';
		message = '';
		saved = false;
		if (!/\.(csv|tsv|json)$/i.test(file.name)) {
			error = 'Choose CSV, TSV, or a JSON array. Other formats are not supported in this preview.';
			return;
		}
		if (file.size > 2 * 1024 * 1024) {
			error = 'Choose a file under 2 MB for this local preview.';
			return;
		}
		busy = true;
		try {
			const text = await file.text();
			filename = file.name;
			raw = text;
			synthetic = false;
			delimiter = file.name.endsWith('.tsv') ? '\t' : ',';
			hasHeader = true;
			profile = null;
			infer();
		} catch {
			error = 'The file could not be read. Please try again.';
		} finally {
			busy = false;
			if (input) input.value = '';
		}
	}
	function sample() {
		filename = 'launch-transfers.sample.csv';
		raw = sampleCsv;
		synthetic = true;
		delimiter = ',';
		hasHeader = true;
		infer();
	}
	function save() {
		if (!profile) return;
		if (
			new Set(profile.headers).size !== profile.headers.length ||
			profile.headers.some((h) => !h.trim())
		) {
			error = 'Give each field a unique, nonempty name.';
			return;
		}
		if (!profile.included.some(Boolean)) {
			error = 'Include at least one field.';
			return;
		}
		if (!profile.headers.some((h, i) => h === profile?.identity && profile.included[i])) {
			error = 'Choose an included field as the identity.';
			return;
		}
		try {
			localStorage.setItem(
				PROFILE_KEY,
				JSON.stringify({ ...profile, rows: profile.rows.slice(0, 100) })
			);
			saved = true;
			error = '';
			message = 'Profile and up to 100 preview rows saved in this browser. Ready to map facts.';
		} catch {
			error =
				'Browser storage is unavailable or full. Your profile is still available on this page.';
		}
	}
</script>

<svelte:head><title>Sources & inference · vux</title></svelte:head>
<main class="studio">
	<StudioHeader
		section="Sources"
		title="Every investigation starts with evidence."
		subtitle="Bring a file, inspect its structure, and decide what becomes a fact."
	/>
	<div class="studio-content">
		<div class="source-layout">
			<section>
				<div
					class:dragging
					class="dropzone"
					role="region"
					aria-label="File drop zone"
					ondragover={(e) => {
						e.preventDefault();
						dragging = true;
					}}
					ondragleave={() => (dragging = false)}
					ondrop={(e) => {
						e.preventDefault();
						dragging = false;
						loadFile(e.dataTransfer?.files[0]);
					}}
				>
					<div class="upload-icon">↥</div>
					<h2>Bring your evidence into focus</h2>
					<p>Drop a file here or choose one from your computer.</p>
					<input
						bind:this={input}
						type="file"
						accept=".csv,.tsv,.json"
						aria-label="Choose evidence file"
						onchange={(e) => loadFile(e.currentTarget.files?.[0])}
						hidden
					/>
					<div class="actions">
						<button class="primary" onclick={() => input.click()} disabled={busy}
							>{busy ? 'Inspecting…' : 'Choose a file'}</button
						><button onclick={sample}>Try launch sample ↗</button>
					</div>
					<small>CSV, TSV, JSON · up to 2 MB · processed only in your browser</small>
				</div>
			</section>
			<aside class="studio-card source-aside">
				<span class="studio-eyebrow">A SMALL FIRST STEP</span>
				<h2>See the shape.<br />Keep the source.</h2>
				<p class="muted">
					Review fields before you build a pipeline. Names and types are suggestions you can change.
				</p>
				<div class="rule"></div>
				<p class="note">
					The launch sample is entirely synthetic. Uploaded files stay on this device; nothing is
					sent to a server.
				</p>
				<a href="/search">Explore the sample investigation →</a>
			</aside>
		</div>
		{#if error}<p class="notice error" role="alert">{error}</p>{/if}
		{#if profile}
			<section class="profile-panel">
				<div class="profile-heading">
					<div>
						<span class="studio-eyebrow">STRUCTURE PREVIEW</span>
						<h2>{profile.name}</h2>
					</div>
					<span class="tag"
						>{profile.synthetic ? 'Synthetic sample' : 'Local file'} · {profile.rows.length} preview rows</span
					>
				</div>
				<div class="profile-controls">
					<label class="field-stack"
						>Delimiter<select
							bind:value={delimiter}
							disabled={!raw || filename.endsWith('.json')}
							onchange={infer}
							><option value=",">Comma</option><option value={'\t'}>Tab</option><option value=";"
								>Semicolon</option
							></select
						></label
					>
					<label class="select-row"
						><input
							type="checkbox"
							bind:checked={hasHeader}
							disabled={!raw || filename.endsWith('.json')}
							onchange={infer}
						/>First row contains field names</label
					>
					<label class="field-stack"
						>Record identity<select bind:value={profile.identity} onchange={() => (saved = false)}
							>{#each profile.headers as h, i}<option value={h} disabled={!profile.included[i]}
									>{h}</option
								>{/each}</select
						></label
					>
					<span class="spacer"></span><span class="note">Suggestions use the first 100 rows.</span>
				</div>
				<div class="table-scroll">
					<table>
						<thead
							><tr
								><th>Include</th><th>Field name</th><th>Suggested type</th><th>Sample value</th><th
									>Filled in preview</th
								></tr
							></thead
						><tbody>
							{#each profile.headers as field, i}<tr
									><td
										><input
											type="checkbox"
											aria-label={`Include ${field}`}
											bind:checked={profile.included[i]}
											onchange={() => (saved = false)}
										/></td
									><td
										><input
											aria-label={`Name for field ${i + 1}`}
											value={field}
											oninput={(e) => {
												if (!profile) return;
												if (profile.identity === field) profile.identity = e.currentTarget.value;
												profile.headers[i] = e.currentTarget.value;
												saved = false;
											}}
										/></td
									><td
										><select
											aria-label={`Type for ${field}`}
											bind:value={profile.types[i]}
											onchange={() => (saved = false)}
											>{#each ['Text', 'Identifier', 'Number', 'Timestamp', 'Boolean'] as type}<option
													>{type}</option
												>{/each}</select
										></td
									><td class="mono">{profile.rows[0]?.[i]?.slice(0, 65) || '—'}</td><td
										>{profile.rows.filter((r) => r[i]).length} / {profile.rows.length}</td
									></tr
								>{/each}
						</tbody>
					</table>
				</div>
				<div class="bottom-bar">
					<div>
						<p class="status-line" role="status">{message}</p>
						<span class="note"
							>A source identifier may need instruction indexes added to uniquely identify a
							transfer.</span
						>
					</div>
					<div class="actions">
						<button onclick={save}>{saved ? '✓ Saved locally' : 'Save field profile'}</button
						>{#if saved}<a class="button-link primary" href="/facts">Map these fields →</a>{/if}
					</div>
				</div>
			</section>
		{:else}<div class="source-empty">
				<span>01 / SOURCE</span>
				<p>
					Your field preview will appear here.<br /><small
						>Start with the sample to explore the complete workflow.</small
					>
				</p>
			</div>{/if}
	</div>
</main>

<style>
	.source-layout {
		display: grid;
		grid-template-columns: minmax(0, 1fr) 280px;
		gap: 22px;
	}
	.dropzone {
		border: 1px dashed var(--line-strong);
		border-radius: 10px;
		min-height: 290px;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		padding: 30px;
		background: radial-gradient(ellipse at 50% 0, #15273e99, transparent 65%);
	}
	.dropzone.dragging {
		border-color: var(--neon-indigo);
		background: #142239;
	}
	.upload-icon {
		width: 49px;
		height: 49px;
		display: grid;
		place-items: center;
		font-size: 27px;
		color: #a7b3ff;
		border: 1px solid #384575;
		background: #161e3b;
		border-radius: 12px;
		margin-bottom: 12px;
	}
	.dropzone p {
		color: var(--muted);
		margin: 0 0 20px;
	}
	.dropzone small {
		color: var(--muted-low);
		font-size: 10px;
		margin-top: 17px;
	}
	.source-aside h2 {
		line-height: 1.35;
	}
	.source-aside a {
		font-size: 11px;
	}
	.profile-panel {
		margin-top: 30px;
	}
	.profile-heading {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 15px;
	}
	.profile-controls {
		display: flex;
		align-items: center;
		gap: 22px;
		padding: 16px 0 20px;
	}
	.profile-controls select {
		min-width: 120px;
	}
	.source-empty {
		display: flex;
		gap: 24px;
		align-items: center;
		padding: 32px 0;
		color: var(--muted);
	}
	.source-empty > span {
		font: 10px monospace;
		letter-spacing: 0.1em;
		color: var(--muted-low);
	}
	.source-empty p {
		line-height: 1.8;
	}
	.source-empty small {
		font-size: 11px;
		color: var(--muted-low);
	}
	td input:not([type='checkbox']) {
		max-width: 210px;
	}
	td select {
		min-width: 120px;
	}
	@media (max-width: 1100px) {
		.source-layout {
			grid-template-columns: 1fr;
		}
		.source-aside {
			display: none;
		}
		.profile-controls {
			flex-wrap: wrap;
		}
		.profile-heading {
			align-items: flex-start;
			flex-direction: column;
		}
	}
	@media (max-width: 760px) {
		.dropzone {
			padding: 20px;
			text-align: center;
		}
		.dropzone h2 {
			font-size: 21px;
		}
		.profile-controls {
			gap: 15px;
		}
	}
</style>
