<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { DEFAULT_SPACE } from '$lib/builder/space';

	onMount(async () => {
		await goto(`/facts/${DEFAULT_SPACE}`, { replaceState: true });
	});
</script>

<svelte:head>
	<title>Facts · vux</title>
</svelte:head>

<div class="facts-empty">
	<p>Opening…</p>
</div>

<style>
	.facts-empty { display: grid; place-items: center; min-height: 60vh; color: var(--muted); font-size: 13px; }
</style>
