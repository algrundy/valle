<script lang="ts">
	// The shared canvas workspace behind both `/build/[space]/[world]` and
	// `/facts/[space]`. A fact definition is just a composition where the
	// primary "Add" action is filtered to fact-kind catalog entries — it
	// reuses this exact graph, canvas, and inspector rather than inventing a
	// second graph format, per the fact-builder brief.
	import Canvas from './Canvas.svelte';
	import Inspector from './Inspector.svelte';
	import Palette from './Palette.svelte';
	import {
		commitComposition,
		getCompositionSubmission,
		isDemoMode,
		loadCatalog,
		loadComposition,
		planComposition,
		saveComposition
	} from '$lib/api/composer';
	import {
		emptyComposition,
		feedbackLinkIds,
		findEntry,
		inputAtCapacity,
		linkExists,
		localDiagnostics,
		newId,
		removeSymbol,
		resolvePort,
		symbolFromCatalog,
		type CanvasLayout,
		type CatalogEntry,
		type Composition,
		type CompositionPlan,
		type ConnectRequest,
		type Diagnostic,
		type Port,
		type SettingValue,
		type SymbolKind
	} from './model';
	import { layoutComposition, placementsFrom } from './layout';
	import { submissionNotice, type Submission } from './deployment';
	import { History } from './history';

	let {
		spaceId,
		compositionId,
		breadcrumb,
		pageTitleSuffix,
		emptyTitle,
		primaryAddLabel = '＋ Add root',
		primaryAddKindFilter = null,
		secondaryAddLabel = null
	}: {
		spaceId: string;
		compositionId: string;
		breadcrumb: string;
		pageTitleSuffix: string;
		emptyTitle: string;
		primaryAddLabel?: string;
		primaryAddKindFilter?: SymbolKind | null;
		/** When set, a second, unrestricted "Add" action is offered next to
		 *  the (possibly kind-filtered) primary one — the fact builder needs
		 *  this so a supporting extractor/target can join the same drawing. */
		secondaryAddLabel?: string | null;
	} = $props();

	let composition = $state<Composition>(emptyComposition('', 'untitled', emptyTitle));
	let layout = $state<CanvasLayout>({ placements: [], branchesReversed: false });
	let revision = $state<bigint>(0n);
	let catalog = $state<CatalogEntry[]>([]);
	let catalogStatus = $state<'loading' | 'ready' | 'unavailable'>('loading');
	let catalogReason = $state('');
	let catalogDigest = $state('');
	let loading = $state(true);
	let demoMode = isDemoMode();

	let catalogReady = $derived(catalogStatus === 'ready');

	let selectedId = $state<string | null>(null);
	let selectedLinkId = $state<string | null>(null);
	let paletteMode = $state<'closed' | 'root' | 'choose-output' | 'downstream'>('closed');
	let rootKindFilter = $state<SymbolKind | null>(null);
	let downstreamSourcePort = $state<string | null>(null);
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
	const history = new History();

	// Bounded observation, never a second submit. Leaving the page cancels it.
	$effect(() => {
		const id = submissionId;
		const space = spaceId;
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
		void open(spaceId, compositionId);
	});

	async function open(space: string, id: string) {
		const version = ++openVersion;
		submissionId = '';
		submission = null;
		deploymentNotice = null;
		loading = true;
		selectedId = null;
		selectedLinkId = null;
		plan = null;
		staleSincePlan = true;
		notice = null;
		history.clear();

		const result = await loadCatalog(space);
		if (version !== openVersion) return;
		if (result.status === 'ready') {
			catalog = result.entries;
			catalogStatus = 'ready';
			catalogDigest = result.catalogDigest;
			catalogReason = '';
		} else {
			catalogStatus = 'unavailable';
			catalogReason = result.reason;
		}

		const saved = await loadComposition(space, id);
		if (version !== openVersion) return;
		if (saved) {
			composition = saved.composition;
			layout = saved.layout;
			revision = saved.revision;
			pinned = new Set(
				saved.layout.placements.filter((placement) => placement.pinned).map((p) => p.symbolId)
			);
		} else {
			composition = emptyComposition(space, id, emptyTitle);
			layout = { placements: [], branchesReversed: false };
			revision = 0n;
			pinned = new Set();
		}
		loading = false;
	}

	/** Every semantic edit invalidates the last plan. Deploy stays available
	 *  but has to re-plan first, so the thing that gets committed is always
	 *  the thing that was previewed. */
	function edited() {
		staleSincePlan = true;
	}

	function snapshot() {
		return { composition: $state.snapshot(composition), layout: $state.snapshot(layout) };
	}

	/** Call BEFORE applying an edit, so the pushed snapshot is what the
	 *  canvas looked like right before this change. */
	function pushHistory() {
		history.push(snapshot());
	}

	function undo() {
		const previous = history.undo(snapshot());
		if (!previous) return;
		composition = previous.composition;
		layout = previous.layout;
		selectedId = null;
		selectedLinkId = null;
		edited();
	}

	function redo() {
		const next = history.redo(snapshot());
		if (!next) return;
		composition = next.composition;
		layout = next.layout;
		selectedId = null;
		selectedLinkId = null;
		edited();
	}

	function onWindowKeyDown(event: KeyboardEvent) {
		const target = event.target as HTMLElement | null;
		if (target && ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName)) return;
		const key = event.key.toLowerCase();
		if ((event.metaKey || event.ctrlKey) && key === 'z' && !event.shiftKey) {
			event.preventDefault();
			undo();
		} else if ((event.metaKey || event.ctrlKey) && (key === 'y' || (key === 'z' && event.shiftKey))) {
			event.preventDefault();
			redo();
		}
	}

	let selected = $derived(composition.symbols.find((symbol) => symbol.id === selectedId) ?? null);
	let selectedEntry = $derived(selected ? findEntry(catalog, selected.catalogRef) : undefined);

	// The canvas shows server diagnostics once a plan exists, and the local
	// checks before that — so a symbol never sits unmarked while obviously
	// incomplete, and never argues with the server once it has spoken.
	let shownDiagnostics = $derived<Diagnostic[]>(
		plan && !staleSincePlan ? plan.diagnostics : localDiagnostics(composition, catalog, catalogReady)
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
		const feedback = feedbackLinkIds(current);
		const hasOutgoing = new Set(current.links.filter((link) => !feedback.has(link.id)).map((link) => link.fromSymbolId));
		return current.symbols.filter((symbol) => !hasOutgoing.has(symbol.id)).length;
	}

	function toggleRootPalette(kindFilter: SymbolKind | null) {
		if (paletteMode === 'root' && rootKindFilter === kindFilter) {
			paletteMode = 'closed';
			return;
		}
		rootKindFilter = kindFilter;
		paletteMode = 'root';
	}

	function beginAddDownstream() {
		if (!selected) return;
		const outputs = selectedEntry?.produces ?? [];
		if (outputs.length > 1) {
			paletteMode = 'choose-output';
		} else {
			downstreamSourcePort = outputs[0]?.name ?? '';
			paletteMode = 'downstream';
		}
	}

	function chooseOutputPort(port: Port) {
		downstreamSourcePort = port.name;
		paletteMode = 'downstream';
	}

	function addFromPalette(entry: CatalogEntry) {
		const symbol = symbolFromCatalog(entry);
		const attachTo = paletteMode === 'downstream' ? selected : null;
		pushHistory();
		let next: Composition = { ...composition, symbols: [...composition.symbols, symbol] };

		if (attachTo) {
			const fromEntry = findEntry(catalog, attachTo.catalogRef);
			const fromPort =
				downstreamSourcePort !== null
					? resolvePort(fromEntry, 'produces', downstreamSourcePort)
					: undefined;
			const candidates = fromPort
				? entry.consumes.filter((port) => port.carries === fromPort.carries)
				: [];
			if (fromPort && candidates.length === 1) {
				next = {
					...next,
					links: [
						...next.links,
						{
							id: newId('link'),
							fromSymbolId: attachTo.id,
							toSymbolId: symbol.id,
							fromPort: fromPort.name,
							toPort: candidates[0].name
						}
					]
				};
			}
			// More than one compatible input (or none): leave it unconnected —
			// the person wires it explicitly on the canvas.
		}

		composition = next;
		paletteMode = 'closed';
		downstreamSourcePort = null;
		selectedId = symbol.id;
		selectedLinkId = null;
		edited();
	}

	function connect(request: ConnectRequest) {
		if (linkExists(composition, request.from, request.to)) return;
		if (request.from.symbolId === request.to.symbolId) return;
		if (inputAtCapacity(composition, catalog, request.to)) return;
		pushHistory();
		composition = {
			...composition,
			links: [
				...composition.links,
				{
					id: newId('link'),
					fromSymbolId: request.from.symbolId,
					toSymbolId: request.to.symbolId,
					fromPort: request.from.port,
					toPort: request.to.port
				}
			]
		};
		edited();
	}

	function moveStart() {
		pushHistory();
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
		pushHistory();
		composition = {
			...composition,
			symbols: composition.symbols.map((symbol) =>
				symbol.id === id ? { ...symbol, ...patch } : symbol
			)
		};
		edited();
	}

	function updateSetting(id: string, name: string, value: SettingValue | undefined) {
		const symbol = composition.symbols.find((item) => item.id === id);
		if (!symbol) return;
		pushHistory();
		const settings = { ...symbol.settings };
		if (value === undefined) delete settings[name];
		else settings[name] = value;
		composition = {
			...composition,
			symbols: composition.symbols.map((item) => (item.id === id ? { ...item, settings } : item))
		};
		edited();
	}

	function unlink(linkId: string) {
		pushHistory();
		composition = {
			...composition,
			links: composition.links.filter((link) => link.id !== linkId)
		};
		if (selectedLinkId === linkId) selectedLinkId = null;
		edited();
	}

	function drop(id: string) {
		pushHistory();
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

	async function refreshCatalog() {
		const result = await loadCatalog(spaceId);
		if (result.status === 'ready') {
			const changed = result.catalogDigest !== catalogDigest;
			catalog = result.entries;
			catalogStatus = 'ready';
			catalogDigest = result.catalogDigest;
			catalogReason = '';
			if (changed && plan) {
				staleSincePlan = true;
				notice = { tone: 'info', text: 'The catalog changed since this was last planned. Validate again before deploying.' };
			}
		} else {
			catalogStatus = 'unavailable';
			catalogReason = result.reason;
		}
	}

	async function runPlan(snap = $state.snapshot(composition)) {
		busy = 'planning';
		notice = null;
		const result = await planComposition(snap, catalog, catalogReady);
		if (snap.compositionId !== compositionId) { busy = 'idle'; return null; }
		plan = result;
		staleSincePlan = JSON.stringify(snap) !== JSON.stringify(composition);
		busy = 'idle';

		if (!result.live) {
			notice = {
				tone: 'info',
				text: 'vapi is unreachable — this is a local check only, nothing was resolved server-side.'
			};
		} else if (result.deployable) {
			notice = { tone: 'ok', text: `Ready to deploy · ${result.compositionDigest.slice(0, 14)}…` };
			if (catalogDigest && result.catalogDigest && result.catalogDigest !== catalogDigest) {
				catalogDigest = result.catalogDigest;
			}
		} else {
			const first = result.diagnostics.find((diagnostic) => diagnostic.severity === 'error');
			notice = { tone: 'bad', text: first?.message ?? 'This system is not deployable yet.' };
		}
		return result;
	}

	async function deploy() {
		if (demoMode) {
			notice = { tone: 'info', text: 'Demo mode never deploys — this palette is not a live catalog.' };
			return;
		}
		// Plan first, always: committing something that was never previewed is
		// how a builder deploys a surprise.
		const snap = $state.snapshot(composition);
		const fresh = await runPlan(snap);
		if (!fresh || !fresh.deployable || !fresh.live) return;
		if (staleSincePlan) {
			notice = { tone: 'info', text: 'The drawing changed during validation. Validate and deploy again.' };
			return;
		}

		busy = 'deploying';
		// Persist BEFORE the request: a lost response must not create a second deployment.
		const key = `vux-deploy:${snap.spaceId}:${snap.compositionId}:${fresh.compositionDigest}`;
		let requestKey = requestKeys.get(key);
		try { requestKey ??= localStorage.getItem(key) ?? undefined; } catch { /* tab-only fallback */ }
		requestKey ??= newId('req');
		requestKeys.set(key, requestKey);
		try { localStorage.setItem(key, requestKey); } catch { /* tab-only fallback */ }
		const receipt = await commitComposition(
			snap,
			'deploy',
			requestKey,
			fresh.compositionDigest
		);
		busy = 'idle';
		if (snap.compositionId !== compositionId) return;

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
		const key = `vux-deploy:${spaceId}:${compositionId}:${submission.sourceDigest}`;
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

	let downstreamMustConsume = $derived.by(() => {
		if (!selected || downstreamSourcePort === null) return null;
		const port = resolvePort(selectedEntry, 'produces', downstreamSourcePort);
		return port ? [port.carries] : null;
	});
</script>

<svelte:window onkeydown={onWindowKeyDown} />

<svelte:head>
	<title>{composition.title} · {pageTitleSuffix} · vux</title>
</svelte:head>

<div class="builder">
	<p class="breadcrumb">{breadcrumb}</p>

	{#if demoMode}
		<p class="demo-banner" role="status">
			Demo mode — showing a fixed local palette, not a live catalog. Deploy is disabled.
		</p>
	{/if}

	<header class="builder-header">
		<div class="title">
			<h1>{composition.title}</h1>
			<span class="badge">{revision === 0n ? 'Draft' : `Rev ${revision}`}</span>
		</div>
		<div class="actions">
			<button type="button" onclick={undo} disabled={!history.canUndo} aria-label="Undo">↺ Undo</button>
			<button type="button" onclick={redo} disabled={!history.canRedo} aria-label="Redo">↻ Redo</button>
			<button type="button" onclick={save} disabled={busy !== 'idle'}>
				{busy === 'saving' ? 'Saving…' : 'Save'}
			</button>
			<button type="button" onclick={() => runPlan()} disabled={busy !== 'idle' || !catalogReady}>
				{busy === 'planning' ? 'Validating…' : 'Validate'}
			</button>
			<button
				class="deploy"
				type="button"
				onclick={deploy}
				disabled={busy !== 'idle' || composition.symbols.length === 0 || !catalogReady || demoMode}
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
			<button type="button" disabled={!catalogReady} onclick={() => toggleRootPalette(primaryAddKindFilter)}>
				{primaryAddLabel}
			</button>
			{#if paletteMode === 'root'}
				<Palette
					{catalog}
					heading={rootKindFilter ? `Add a ${rootKindFilter}` : 'Add a root'}
					kindFilter={rootKindFilter}
					onpick={addFromPalette}
					ondismiss={() => (paletteMode = 'closed')}
				/>
			{/if}
			{#if paletteMode === 'choose-output' && selectedEntry}
				<div class="port-picker" role="dialog" aria-label="Choose an output">
					<header>
						<h2>Which output?</h2>
						<button class="dismiss" type="button" onclick={() => (paletteMode = 'closed')} aria-label="Close">✕</button>
					</header>
					{#each selectedEntry.produces as port (port.name)}
						<button type="button" class="port-choice" onclick={() => chooseOutputPort(port)}>
							<b>{port.label}</b>
							<small>{port.carries}</small>
						</button>
					{/each}
				</div>
			{/if}
			{#if paletteMode === 'downstream' && selected}
				{@const source = selected}
				<Palette
					{catalog}
					heading={`Downstream of ${source.label}`}
					mustConsume={downstreamMustConsume ?? producedCarries}
					onpick={addFromPalette}
					ondismiss={() => { paletteMode = 'closed'; downstreamSourcePort = null; }}
				/>
			{/if}
		</div>
		{#if secondaryAddLabel}
			<button type="button" disabled={!catalogReady} onclick={() => toggleRootPalette(null)}>
				{secondaryAddLabel}
			</button>
		{/if}
		<button type="button" onclick={arrange}>⤫ Arrange branches</button>
		<button type="button" onclick={refreshCatalog}>⟳ Refresh catalog</button>

		<div class="api-state" class:live={catalogReady} class:fallback={!catalogReady}>
			<span></span>{catalogStatus === 'loading' ? 'connecting…' : catalogReady ? 'vapi live' : 'catalog unavailable'}
		</div>
	</div>

	{#if catalogStatus === 'unavailable'}
		<p class="notice bad" role="alert">
			The component catalog is unavailable{catalogReason ? `: ${catalogReason}` : '.'} This draft
			is still shown, but adding pieces, validating, and deploying are disabled until it comes back.
		</p>
	{/if}

	<div class="stage">
		{#if loading}
			<div class="canvas-placeholder">Opening…</div>
		{:else}
			<Canvas
				{composition}
				{layout}
				{catalog}
				diagnostics={shownDiagnostics}
				{selectedId}
				{selectedLinkId}
				onselect={(id) => (selectedId = id)}
				onselectlink={(id) => (selectedLinkId = id)}
				onmovestart={moveStart}
				onmove={moveSymbol}
				onconnect={connect}
				onunlink={unlink}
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
				onreplace={(entry, settings) =>
					updateSymbol(active.id, { catalogRef: entry.ref, kind: entry.kind, settings })}
				onunlink={unlink}
				onremove={() => drop(active.id)}
				onclose={() => (selectedId = null)}
				onaddDownstream={beginAddDownstream}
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
	.demo-banner {
		margin: 0 0 10px;
		padding: 8px 12px;
		border: 1px solid color-mix(in srgb, var(--status-warning) 45%, var(--line));
		border-radius: 9px;
		background: rgba(250, 178, 25, 0.1);
		color: #f0d5a0;
		font-size: 12px;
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
	.toolbar button:hover:not(:disabled) {
		background: var(--ink-raised);
	}
	.toolbar button:disabled {
		opacity: 0.45;
		cursor: not-allowed;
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

	.port-picker {
		position: absolute;
		z-index: 20;
		top: 52px;
		left: 0;
		width: 240px;
		display: flex;
		flex-direction: column;
		padding: 12px;
		border: 1px solid var(--line-strong);
		border-radius: 13px;
		background: var(--ink);
		box-shadow: 0 22px 55px rgba(0, 0, 0, 0.6);
	}
	.port-picker header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		margin-bottom: 8px;
	}
	.port-picker h2 {
		margin: 0;
		font-family: Georgia, serif;
		font-size: 13px;
		font-weight: 500;
	}
	.port-picker .dismiss {
		border: 0;
		background: transparent;
		color: var(--muted);
		cursor: pointer;
	}
	.port-choice {
		display: flex;
		flex-direction: column;
		gap: 2px;
		padding: 8px;
		border: 1px solid transparent;
		border-radius: 9px;
		background: transparent;
		text-align: left;
		cursor: pointer;
	}
	.port-choice:hover {
		background: var(--ink-raised);
		border-color: var(--line);
	}
	.port-choice small {
		color: var(--muted);
		font-size: 10px;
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
