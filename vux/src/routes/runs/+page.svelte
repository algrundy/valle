<script lang="ts">
	import { watchExecution, type ExecutionLogEvent } from '$lib/api/execution';

	let executionId = $state('run-001');
	let events = $state<ExecutionLogEvent[]>([]);
	let status = $state<'idle' | 'watching' | 'live' | 'fallback'>('idle');

	async function watch() {
		if (!executionId.trim()) return;
		events = [];
		status = 'watching';
		const result = await watchExecution(executionId.trim());
		events = result.events;
		status = result.live ? 'live' : 'fallback';
	}
</script>

<svelte:head>
	<title>Runs · vux</title>
</svelte:head>

<div class="page runs-page">
	<header class="page-header">
		<span class="eyebrow">Dozer</span>
		<h1>Runs</h1>
		<p>Watch an execution's event stream as vapi's ExecutionService replays it.</p>
	</header>

	<form class="watch-form" onsubmit={(event) => { event.preventDefault(); watch(); }}>
		<input bind:value={executionId} placeholder="execution id" aria-label="Execution id" />
		<button type="submit" disabled={status === 'watching'}>
			{status === 'watching' ? 'Watching…' : 'Watch'}
		</button>
		{#if status === 'live' || status === 'fallback'}
			<span class="api-state" class:live={status === 'live'} class:fallback={status === 'fallback'}>
				<span></span>{status === 'live' ? 'vapi live' : 'local fixture'}
			</span>
		{/if}
	</form>

	<ol class="event-log">
		{#each events as event}
			<li>
				<span class="sequence">{event.sequence}</span>
				<span class="stage">{event.stage}</span>
				<span class="message">{event.message}</span>
			</li>
		{:else}
			<li class="empty">No events yet — enter an execution id and watch.</li>
		{/each}
	</ol>
</div>

<style>
	.runs-page { max-width: 760px; margin: 0 auto; padding: 40px 32px 60px; }
	.eyebrow { color: var(--muted); font-size: 11px; text-transform: uppercase; letter-spacing: 0.12em; }
	h1 { margin: 8px 0 6px; font-family: Georgia, serif; font-size: 30px; font-weight: 500; }
	.page-header p { margin: 0; color: var(--muted); font-size: 13px; }
	.watch-form { display: flex; align-items: center; gap: 9px; margin: 24px 0 18px; }
	.watch-form input { flex: 1; max-width: 280px; height: 38px; padding: 0 12px; border: 1px solid var(--line); border-radius: 9px; background: var(--ink); color: var(--text); outline: none; }
	.watch-form input:focus { border-color: var(--neon-indigo); box-shadow: 0 0 0 3px rgba(69, 90, 220, .16); }
	.watch-form button { height: 38px; padding: 0 14px; border: 1px solid var(--line-strong); border-radius: 9px; background: var(--ink); color: inherit; cursor: pointer; }
	.watch-form button:disabled { opacity: 0.6; cursor: default; }
	.api-state { display: flex; align-items: center; gap: 0.42rem; margin-left: 4px; color: var(--muted); font-size: 0.68rem; letter-spacing: 0.08em; text-transform: uppercase; }
	.api-state span { width: 0.42rem; height: 0.42rem; border-radius: 50%; background: var(--muted-low); }
	.api-state.live { color: #b7d8bd; }
	.api-state.live span { background: var(--status-good); }
	.api-state.fallback { color: #f0d5a0; }
	.api-state.fallback span { background: var(--status-warning); }
	.event-log { margin: 0; padding: 0; list-style: none; border: 1px solid var(--line); border-radius: 12px; background: var(--black-raised); overflow: hidden; }
	.event-log li { display: flex; gap: 14px; padding: 12px 16px; border-top: 1px solid var(--line); font-size: 12px; }
	.event-log li:first-child { border-top: 0; }
	.sequence { color: var(--muted-low); font-family: ui-monospace, monospace; }
	.stage { min-width: 90px; color: #91a1ff; text-transform: uppercase; font-size: 10px; letter-spacing: 0.06em; }
	.message { color: var(--text-soft); }
	.empty { color: var(--muted-low); }
</style>
