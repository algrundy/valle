<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { loadWorlds } from '$lib/api/build';
	import { DEFAULT_SPACE } from '$lib/builder/space';

	let state = $state<'loading' | 'empty'>('loading');

	onMount(async () => {
		const { worlds } = await loadWorlds();
		if (worlds[0]) {
			await goto(`/build/${DEFAULT_SPACE}/${worlds[0].id}`, { replaceState: true });
		} else {
			state = 'empty';
		}
	});
</script>

<svelte:head>
	<title>Build · vux</title>
</svelte:head>

<div class="build-empty">
	{#if state === 'loading'}
		<p>Loading worlds…</p>
	{:else}
		<p>No worlds to build yet. Create one from the <a href="/worlds">Worlds</a> page.</p>
	{/if}
</div>

<style>
	.build-empty { display: grid; place-items: center; min-height: 60vh; color: var(--muted); font-size: 13px; }
	.build-empty a { color: #91a1ff; }
</style>
