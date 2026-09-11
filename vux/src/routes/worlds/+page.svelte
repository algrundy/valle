<script lang="ts">
	import { onMount } from 'svelte';
	import { loadWorlds } from '$lib/api/build';
	import type { WorldSummary } from '$lib/build/contracts';
	import { DEFAULT_SPACE } from '$lib/builder/space';

	let worlds = $state<WorldSummary[]>([]);
	let apiStatus = $state<'loading' | 'live' | 'fallback'>('loading');

	onMount(async () => {
		const result = await loadWorlds();
		worlds = result.worlds;
		apiStatus = result.live ? 'live' : 'fallback';
	});
</script>

<svelte:head>
	<title>Worlds · vux</title>
</svelte:head>

<div class="page worlds-page">
	<header class="page-header">
		<div>
			<span class="eyebrow">Dozer</span>
			<h1>Worlds</h1>
			<p>Every ECS world VAPI can compile, each one owning its own systems, blueprints, and facts.</p>
		</div>
		<div class="api-state" class:live={apiStatus === 'live'} class:fallback={apiStatus === 'fallback'}>
			<span></span>{apiStatus === 'live' ? 'vapi live' : apiStatus === 'fallback' ? 'local fixtures' : 'connecting'}
		</div>
	</header>

	<div class="world-grid">
		{#each worlds as world}
			<a class="world-card" href={`/build/${DEFAULT_SPACE}/${world.id}`}>
				<div class="world-card-top">
					<span class:valid={world.valid} class:invalid={!world.valid} class="status-dot"></span>
					<span class="world-status">{world.valid ? 'Valid' : 'Invalid'}</span>
				</div>
				<h2>{world.label}</h2>
				<p class="world-id">{world.id}</p>
				<div class="world-metrics">
					<div><b>{world.systemCount}</b><span>systems</span></div>
					<div><b>{world.blueprintCount}</b><span>blueprints</span></div>
				</div>
			</a>
		{:else}
			{#if apiStatus !== 'loading'}
				<p class="empty">No worlds yet.</p>
			{/if}
		{/each}
	</div>
</div>

<style>
	.worlds-page { max-width: 980px; margin: 0 auto; padding: 40px 32px 60px; }
	.page-header { display: flex; align-items: flex-start; justify-content: space-between; gap: 24px; margin-bottom: 32px; }
	.eyebrow { color: var(--muted); font-size: 11px; text-transform: uppercase; letter-spacing: 0.12em; }
	h1 { margin: 8px 0 6px; font-family: Georgia, serif; font-size: 30px; font-weight: 500; }
	.page-header p { margin: 0; max-width: 46ch; color: var(--muted); font-size: 13px; line-height: 1.6; }
	.world-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 16px; }
	.world-card { display: block; padding: 20px; border: 1px solid var(--line); border-radius: 14px; background: linear-gradient(160deg, var(--ink), #070b11); text-decoration: none; color: inherit; transition: border-color 0.15s, transform 0.15s, box-shadow 0.15s; }
	.world-card:hover { border-color: var(--neon-indigo); transform: translateY(-2px); box-shadow: 0 0 24px rgba(69, 90, 220, .18); }
	.world-card-top { display: flex; align-items: center; gap: 7px; }
	.status-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted-low); }
	.status-dot.valid { background: var(--status-good); box-shadow: 0 0 10px color-mix(in srgb, var(--status-good) 50%, transparent); }
	.status-dot.invalid { background: var(--status-critical); box-shadow: 0 0 10px color-mix(in srgb, var(--status-critical) 50%, transparent); }
	.world-status { color: var(--muted); font-size: 10px; text-transform: uppercase; letter-spacing: 0.1em; }
	.world-card h2 { margin: 12px 0 3px; font-family: Georgia, serif; font-size: 19px; font-weight: 500; }
	.world-id { margin: 0; color: var(--muted-low); font-size: 11px; font-family: ui-monospace, monospace; }
	.world-metrics { display: flex; gap: 18px; margin-top: 16px; }
	.world-metrics b { display: block; font-family: Georgia, serif; font-size: 20px; font-weight: 500; }
	.world-metrics span { color: var(--muted-low); font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; }
	.empty { color: var(--muted-low); font-size: 13px; }

	.api-state { display: flex; align-items: center; gap: 0.42rem; flex: 0 0 auto; padding: 7px 11px; border: 1px solid var(--line); border-radius: 20px; color: var(--muted); font-size: 0.68rem; letter-spacing: 0.08em; text-transform: uppercase; white-space: nowrap; }
	.api-state span { width: 0.42rem; height: 0.42rem; border-radius: 50%; background: var(--muted-low); }
	.api-state.live { color: #b7d8bd; }
	.api-state.live span { background: var(--status-good); box-shadow: 0 0 8px color-mix(in srgb, var(--status-good) 50%, transparent); }
	.api-state.fallback { color: #f0d5a0; }
	.api-state.fallback span { background: var(--status-warning); }
</style>
