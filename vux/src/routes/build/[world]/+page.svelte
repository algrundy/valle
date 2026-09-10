<script lang="ts">
	import { page } from '$app/state';
	import Canvas from '$lib/builder/Canvas.svelte';
	import Inspector from '$lib/builder/Inspector.svelte';
	import Palette from '$lib/builder/Palette.svelte';
	import {
		commitComposition,
		getCompositionSubmission,
		loadCatalog,
		loadComposition,
		planComposition,
		saveComposition
	} from '$lib/api/composer';
	import {
		emptyComposition,
		findEntry,
		linkExists,
		localDiagnostics,
		newId,
		removeSymbol,
		soleConsumedPort,
		soleProducedPort,
		symbolFromCatalog,
		wouldCycle,
		type CanvasLayout,
		type CatalogEntry,
		type Composition,
		type CompositionPlan,
		type Diagnostic,
		type SettingValue
	} from '$lib/builder/model';
	import { layoutComposition, placementsFrom } from '$lib/builder/layout';
	import { submissionNotice, type Submission } from '$lib/builder/deployment';

	const SPACE_ID = 'sec-research';

	let compositionId = $derived(page.params.world ?? 'untitled');

	let composition = $state<Composition>(emptyComposition(SPACE_ID, 'untitled', 'Untitled system'));
	let layout = $state<CanvasLayout>({ placements: [], branchesReversed: false });
	let revision = $state<bigint>(0n);
	let catalog = $state<CatalogEntry[]>([]);
	let live = $state(false);
	let loading = $state(true);

	let selectedId = $state<string | null>(null);
	let paletteMode = $state<'closed' | 'root' | 'downstream'>('closed');
	let plan = $state<CompositionPlan | null>(null);
	let busy = $state<'idle' | 'planning' | 'deploying' | 'saving'>('idle');
	let notice = $state<{ tone: 'ok' | 'bad' | 'info'; text: string } | null>(null);
	/** Symbols the person has dragged. Everything else keeps auto-arranging. */
	let pinned = $state<Set<string>>(new Set());
	/** Dirty since the last successful plan — a digest can only be committed
	 *  while it still describes what is on screen. */
	let staleSincePlan = $state(true);
	let submission = $state<Submission | null>(null);
	let submissionId = $state('');
	let watchAttempt = $state(0);
	let deploymentNotice = $state<{ tone: 'ok' | 'bad' | 'info'; text: string } | null>(null);
	const requestKeys = new Map<string, string>();
	let openVersion = 0;

	// Bounded observation, never a second submit. Leaving the page cancels it.
	$effect(() => {
		const id = submissionId;
		const space = SPACE_ID;
		void watchAttempt;
		if (!id) return;
		let cancelled = false;
		let timer: ReturnType<typeof setTimeout>;
		const deadline = Date.now() + 120_000;
		async function poll() {
			try {
				const result = await getCompositionSubmission(space, id);
				if (cancelled) return;
				submission = result;
				deploymentNotice = submissionNotice(result);
				if (submissionNotice(result).terminal) return;
			} catch {
				if (cancelled) return;
				deploymentNotice = { tone: 'info', text: 'Status is temporarily unavailable. The submission may still be progressing.' };
			}
			if (Date.now() < deadline) timer = setTimeout(poll, 2000);
			else deploymentNotice = { tone: 'info', text: 'Stopped waiting after two minutes. Use Check status; this does not submit again.' };
		}
		void poll();
		return () => { cancelled = true; clearTimeout(timer); };
	});

	$effect(() => {
		void open(compositionId);
	});

	async function open(id: string) {
		const version = ++openVersion;
		submissionId = '';
		submission = null;
		deploymentNotice = null;
		loading = true;
		selectedId = null;
		plan = null;
		staleSincePlan = true;
		notice = null;

		const palette = await loadCatalog(SPACE_ID);
		if (version !== openVersion) return;
		catalog = palette.entries;
		live = palette.live;

		const saved = await loadComposition(SPACE_ID, id);
		if (version !== openVersion) return;
		if (saved) {
			composition = saved.composition;
			layout = saved.layout;
			revision = saved.revision;
			pinned = new Set(
				saved.layout.placements.filter((placement) => placement.pinned).map((p) => p.symbolId)
			);
		} else {
			composition = emptyComposition(SPACE_ID, id, titleFrom(id));
			layout = { placements: [], branchesReversed: false };
			revision = 0n;
			pinned = new Set();
		}
		loading = false;
	}

	function titleFrom(id: string): string {
		return id
			.split(/[-_]/)
			.filter(Boolean)
			.map((part, index) => (index === 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
			.join(' ');
	}

	/** Every edit invalidates the last plan. Deploy stays available but has to
	 *  re-plan first, so the thing that gets committed is always the thing
	 *  that was previewed. */
	function edited() {
		staleSincePlan = true;
	}

	let selected = $derived(composition.symbols.find((symbol) => symbol.id === selectedId) ?? null);

	// The canvas shows server diagnostics once a plan exists, and the local
	// checks before that — so a symbol never sits unmarked while obviously
	// incomplete, and never argues with the server once it has spoken.
	let shownDiagnostics = $derived<Diagnostic[]>(
		plan && !staleSincePlan ? plan.diagnostics : localDiagnostics(composition, catalog)
	);
	let errorCount = $derived(
		shownDiagnostics.filter((diagnostic) => diagnostic.severity === 'error').length
	);

	let laidOut = $derived(layoutComposition(composition, layout));
	let pathCount = $derived(
		plan && !staleSincePlan
			? plan.summary.parallelPathCount
			: countTerminals(composition)
	);

	function countTerminals(current: Composition): number {
		const hasOutgoing = new Set(current.links.map((link) => link.fromSymbolId));
		return current.symbols.filter((symbol) => !hasOutgoing.has(symbol.id)).length;
	}

	function addFromPalette(entry: CatalogEntry) {
		const symbol = symbolFromCatalog(entry);
		const attachTo = paletteMode === 'downstream' ? selected : null;
		composition = { ...composition, symbols: [...composition.symbols, symbol] };

		if (attachTo) {
			const fromEntry = findEntry(catalog, attachTo.catalogRef);
			composition = {
				...composition,
				links: [
					...composition.links,
					{
						id: newId('link'),
						fromSymbolId: attachTo.id,
						toSymbolId: symbol.id,
						fromPort: soleProducedPort(fromEntry),
						toPort: soleConsumedPort(entry)
					}
				]
			};
		}

		paletteMode = 'closed';
		selectedId = symbol.id;
		edited();
	}

	function connect(fromId: string, toId: string) {
		if (linkExists(composition, fromId, toId) || wouldCycle(composition, fromId, toId)) return;
		const from = composition.symbols.find((symbol) => symbol.id === fromId);
		const to = composition.symbols.find((symbol) => symbol.id === toId);
		composition = {
			...composition,
			links: [
				...composition.links,
				{
					id: newId('link'),
					fromSymbolId: fromId,
					toSymbolId: toId,
					fromPort: soleProducedPort(findEntry(catalog, from?.catalogRef ?? '')),
					toPort: soleConsumedPort(findEntry(catalog, to?.catalogRef ?? ''))
				}
			]
		};
		edited();
	}

	function moveSymbol(id: string, x: number, y: number) {
		pinned = new Set(pinned).add(id);
		const others = layout.placements.filter((placement) => placement.symbolId !== id);
		layout = {
			...layout,
			placements: [...others, { symbolId: id, x, y, pinned: true }]
		};
	}

	function updateSymbol(id: string, patch: Partial<(typeof composition.symbols)[number]>) {
		composition = {
			...composition,
			symbols: composition.symbols.map((symbol) =>
				symbol.id === id ? { ...symbol, ...patch } : symbol
			)
		};
		edited();
	}

	function updateSetting(id: string, name: string, value: SettingValue) {
		const symbol = composition.symbols.find((item) => item.id === id);
		if (!symbol) return;
		updateSymbol(id, { settings: { ...symbol.settings, [name]: value } });
	}

	function unlink(linkId: string) {
		composition = {
			...composition,
			links: composition.links.filter((link) => link.id !== linkId)
		};
		edited();
	}

	function drop(id: string) {
		composition = removeSymbol(composition, id);
		if (selectedId === id) selectedId = null;
		edited();
	}

	function arrange() {
		// Flipping branch order is only meaningful for symbols the canvas
		// still owns, so this also releases everything that was dragged.
		pinned = new Set();
		layout = {
			placements: layout.placements.map((placement) => ({ ...placement, pinned: false })),
			branchesReversed: !layout.branchesReversed
		};
	}

	async function runPlan(snapshot = $state.snapshot(composition)) {
		busy = 'planning';
		notice = null;
		const result = await planComposition(snapshot, catalog);
		if (snapshot.compositionId !== compositionId) { busy = 'idle'; return null; }
		plan = result;
		staleSincePlan = JSON.stringify(snapshot) !== JSON.stringify(composition);
		live = result.live;
		busy = 'idle';

		if (!result.live) {
			notice = {
				tone: 'info',
				text: 'vapi is unreachable — this is a local check only, nothing was resolved server-side.'
			};
		} else if (result.deployable) {
			notice = { tone: 'ok', text: `Ready to deploy · ${result.compositionDigest.slice(0, 14)}…` };
		} else {
			const first = result.diagnostics.find((diagnostic) => diagnostic.severity === 'error');
			notice = { tone: 'bad', text: first?.message ?? 'This system is not deployable yet.' };
		}
		return result;
	}

	async function deploy() {
		// Plan first, always: committing something that was never previewed is
		// how a builder deploys a surprise.
		const snapshot = $state.snapshot(composition);
		const fresh = await runPlan(snapshot);
		if (!fresh || !fresh.deployable || !fresh.live) return;
		if (staleSincePlan) {
			notice = { tone: 'info', text: 'The drawing changed during validation. Validate and deploy again.' };
			return;
		}

		busy = 'deploying';
		// Persist BEFORE the request: a lost response must not create a second deployment.
		const key = `vux-deploy:${snapshot.spaceId}:${snapshot.compositionId}:${fresh.compositionDigest}`;
		let requestKey = requestKeys.get(key);
		try { requestKey ??= localStorage.getItem(key) ?? undefined; } catch { /* tab-only fallback */ }
		requestKey ??= newId('req');
		requestKeys.set(key, requestKey);
		try { localStorage.setItem(key, requestKey); } catch { /* tab-only fallback */ }
		const receipt = await commitComposition(
			snapshot,
			'deploy',
			requestKey,
			fresh.compositionDigest
		);
		busy = 'idle';
		if (snapshot.compositionId !== compositionId) return;

		if (receipt.accepted) {
			submissionId = receipt.submissionId;
			watchAttempt += 1;
			notice = {
				tone: 'info',
				text: receipt.replayed
					? 'Showing the original submission; no duplicate was created.'
					: 'Accepted by Valled’s inbox. Watching deployment status…'
			};
			plan = receipt.plan;
		} else {
			const first = receipt.plan.diagnostics.find(
				(diagnostic) => diagnostic.severity === 'error'
			);
			notice = { tone: 'bad', text: first ? `${first.message} ${first.remedy}` : 'Deployment was refused.' };
			plan = receipt.live ? receipt.plan : {
				...fresh, deployable: false, diagnostics: [...fresh.diagnostics, ...receipt.plan.diagnostics]
			};
		}
	}

	async function save() {
		busy = 'saving';
		const outcome = await saveComposition(
			composition,
			{ ...layout, placements: placementsFrom(laidOut.symbols, pinned) },
			revision
		);
		busy = 'idle';

		if (outcome.conflict && outcome.current) {
			notice = {
				tone: 'bad',
				text: 'This draft changed elsewhere. Reload before saving over it.'
			};
			return;
		}
		revision = outcome.revision;
		notice = outcome.live
			? { tone: 'ok', text: 'Draft saved.' }
			: { tone: 'info', text: 'vapi is unreachable — the draft is only in this tab.' };
	}

	function startNewAttempt() {
		if (!submission) return;
		const key = `vux-deploy:${SPACE_ID}:${compositionId}:${submission.sourceDigest}`;
		const requestKey = newId('req');
		requestKeys.set(key, requestKey);
		try { localStorage.setItem(key, requestKey); } catch { /* tab-only fallback */ }
		void deploy();
	}

	let producedCarries = $derived.by(() => {
		if (!selected) return null;
		const entry = findEntry(catalog, selected.catalogRef);
		return entry ? entry.produces.map((port) => port.carries) : null;
	});
</script>

<svelte:head>
	<title>{composition.title} · Build · vux</title>
</svelte:head>

<div class="builder">
	<p class="breadcrumb">Worlds / {titleFrom(compositionId)} / System</p>

	<header class="builder-header">
		<div class="title">
			<h1>{composition.title}</h1>
			<span class="badge">{revision === 0n ? 'Draft' : `Rev ${revision}`}</span>
		</div>
		<div class="actions">
			<button type="button" onclick={save} disabled={busy !== 'idle'}>
				{busy === 'saving' ? 'Saving…' : 'Save'}
			</button>
			<button type="button" onclick={() => runPlan()} disabled={busy !== 'idle'}>
				{busy === 'planning' ? 'Validating…' : 'Validate'}
			</button>
			<button
				class="deploy"
				type="button"
				onclick={deploy}
				disabled={busy !== 'idle' || composition.symbols.length === 0}
			>
				{busy === 'deploying' ? 'Deploying…' : 'Deploy'}
			</button>
		</div>
	</header>

	{#if notice}
		<p class="notice" class:ok={notice.tone === 'ok'} class:bad={notice.tone === 'bad'}>
			{notice.text}
		</p>
	{/if}
	{#if submissionId}
		<section aria-label="Deployment status" aria-live="polite">
			<p class="notice" class:ok={deploymentNotice?.tone === 'ok'} class:bad={deploymentNotice?.tone === 'bad'}>
				{deploymentNotice?.text ?? 'Waiting for Valled…'}
			</p>
			<p>Submission: <code>{submissionId}</code></p>
			<button type="button" onclick={() => watchAttempt += 1}>Check status</button>
			{#if submission && (submission.status === 'rejected' || submission.deployments.some((item) => item.status === 'failed' || item.status === 'stopped'))}
				<button type="button" onclick={startNewAttempt} disabled={busy !== 'idle'}>Submit a new attempt</button>
			{/if}
			{#each submission?.deployments ?? [] as deployment (deployment.deploymentId)}
				<p>{deployment.worldId} · revision {deployment.revision} · {deployment.status} · <code>{deployment.deploymentId}</code></p>
				<ul>
					{#each deployment.runners as runner (runner.runnerId)}
						<li>{runner.runnerId} · {runner.lane} · {runner.status}{runner.lastError ? ` — ${runner.lastError}` : ''}</li>
					{/each}
				</ul>
			{/each}
		</section>
	{/if}

	<div class="toolbar">
		<div class="tool-anchor">
			<button type="button" onclick={() => (paletteMode = paletteMode === 'root' ? 'closed' : 'root')}>
				＋ Add root
			</button>
			{#if paletteMode === 'root'}
				<Palette
					{catalog}
					heading="Add a root"
					onpick={addFromPalette}
					ondismiss={() => (paletteMode = 'closed')}
				/>
			{/if}
			{#if paletteMode === 'downstream' && selected}
				{@const source = selected}
				<Palette
					{catalog}
					heading={`Downstream of ${source.label}`}
					mustConsume={producedCarries}
					onpick={addFromPalette}
					ondismiss={() => (paletteMode = 'closed')}
				/>
			{/if}
		</div>
		<button type="button" onclick={arrange}>⤫ Arrange branches</button>

		<div class="api-state" class:live class:fallback={!live}>
			<span></span>{live ? 'vapi live' : 'local only'}
		</div>
	</div>

	<div class="stage">
		{#if loading}
			<div class="canvas-placeholder">Opening…</div>
		{:else}
			<Canvas
				{composition}
				{layout}
				diagnostics={shownDiagnostics}
				{selectedId}
				onselect={(id) => (selectedId = id)}
				onmove={moveSymbol}
				onconnect={connect}
			/>
		{/if}

		{#if selected}
			{@const active = selected}
			<Inspector
				symbol={active}
				{composition}
				{catalog}
				diagnostics={shownDiagnostics}
				onlabel={(value) => updateSymbol(active.id, { label: value })}
				onannotation={(value) => updateSymbol(active.id, { annotation: value })}
				onsetting={(name, value) => updateSetting(active.id, name, value)}
				onunlink={unlink}
				onremove={() => drop(active.id)}
				onclose={() => (selectedId = null)}
				onaddDownstream={() => (paletteMode = 'downstream')}
			/>
		{/if}
	</div>

	<footer class="status">
		<span class:good={errorCount === 0 && composition.symbols.length > 0} class:bad={errorCount > 0}>
			{#if composition.symbols.length === 0}
				Empty system
			{:else if errorCount > 0}
				{errorCount} problem{errorCount === 1 ? '' : 's'}
			{:else}
				Valid system
			{/if}
		</span>
		· {composition.symbols.length} symbol{composition.symbols.length === 1 ? '' : 's'}
		· {pathCount} parallel path{pathCount === 1 ? '' : 's'}
		{#if plan && !staleSincePlan && plan.units.length > 0}
			· {plan.units.length} unit{plan.units.length === 1 ? '' : 's'}
		{/if}
		<span class="hint">Click any symbol to inspect it</span>
	</footer>
</div>

<style>
	.builder {
		display: flex;
		flex-direction: column;
		min-height: 100vh;
		padding: 22px 28px 0;
	}
	.breadcrumb {
		margin: 0 0 10px;
		color: var(--muted-low);
		font-size: 11px;
	}

	.builder-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
	}
	.title {
		display: flex;
		align-items: center;
		gap: 10px;
	}
	.title h1 {
		margin: 0;
		font-family: Georgia, serif;
		font-size: 26px;
		font-weight: 500;
	}
	.badge {
		padding: 3px 10px;
		border-radius: 20px;
		background: rgba(69, 90, 220, 0.18);
		color: #aeb9ff;
		font-size: 10px;
		letter-spacing: 0.06em;
	}

	.actions {
		display: flex;
		gap: 9px;
	}
	.actions button {
		height: 38px;
		padding: 0 16px;
		border: 1px solid var(--line-strong);
		border-radius: 9px;
		background: var(--ink);
		color: inherit;
		cursor: pointer;
	}
	.actions button:hover:not(:disabled) {
		background: var(--ink-raised);
	}
	.actions button:disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}
	/* Deploy is the only irreversible control on the page, so it is the only
	   one that gets a filled treatment. */
	.actions .deploy {
		border-color: transparent;
		background: linear-gradient(180deg, #f0902f, #d9741d);
		color: #1a0f03;
		font-weight: 600;
		box-shadow: 0 0 18px rgba(236, 135, 48, 0.32);
	}
	.actions .deploy:hover:not(:disabled) {
		background: linear-gradient(180deg, #f79a38, #e07d22);
	}

	.notice {
		margin: 12px 0 0;
		padding: 9px 12px;
		border: 1px solid var(--line);
		border-radius: 9px;
		background: var(--ink);
		color: var(--muted);
		font-size: 12px;
	}
	.notice.ok {
		border-color: color-mix(in srgb, var(--status-good) 40%, var(--line));
		color: #9bd6a6;
	}
	.notice.bad {
		border-color: color-mix(in srgb, var(--status-critical) 45%, var(--line));
		color: #e39b9b;
	}

	.toolbar {
		display: flex;
		align-items: center;
		gap: 9px;
		margin: 16px 0;
	}
	.tool-anchor {
		position: relative;
	}
	.toolbar button {
		height: 36px;
		padding: 0 13px;
		border: 1px solid var(--line-strong);
		border-radius: 9px;
		background: var(--ink);
		color: inherit;
		font-size: 12px;
		cursor: pointer;
	}
	.toolbar button:hover {
		background: var(--ink-raised);
	}
	.api-state {
		display: flex;
		align-items: center;
		gap: 0.42rem;
		margin-left: auto;
		color: var(--muted);
		font-size: 0.68rem;
		letter-spacing: 0.08em;
		text-transform: uppercase;
	}
	.api-state span {
		width: 0.42rem;
		height: 0.42rem;
		border-radius: 50%;
		background: var(--muted-low);
	}
	.api-state.live {
		color: #b7d8bd;
	}
	.api-state.live span {
		background: var(--status-good);
		box-shadow: 0 0 8px color-mix(in srgb, var(--status-good) 50%, transparent);
	}
	.api-state.fallback {
		color: #f0d5a0;
	}
	.api-state.fallback span {
		background: var(--status-warning);
	}

	.stage {
		display: flex;
		flex: 1;
		gap: 16px;
		min-height: 0;
		padding-bottom: 16px;
	}
	.canvas-placeholder {
		display: grid;
		flex: 1;
		place-items: center;
		min-height: 520px;
		border: 1px solid var(--line);
		border-radius: 14px;
		background: var(--black);
		color: var(--muted);
		font-size: 13px;
	}

	.status {
		display: flex;
		gap: 6px;
		padding: 12px 4px 18px;
		color: var(--muted-low);
		font-size: 11px;
	}
	.status .good {
		color: #8fc79a;
	}
	.status .bad {
		color: #e39b9b;
	}
	.status .hint {
		margin-left: auto;
	}
</style>
