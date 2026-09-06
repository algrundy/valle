<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { loadWorlds } from '$lib/api/build';

	let { children } = $props();

	const nav = [
		{ href: '/worlds', label: 'Worlds', icon: '◈' },
		{ href: '/build', label: 'Build', icon: '▣' },
		{ href: '/facts', label: 'Facts', icon: '◇' },
		{ href: '/search', label: 'Search', icon: '⌕' },
		{ href: '/runs', label: 'Runs', icon: '↻' }
	];

	let worldCount = $state<number | null>(null);

	function isActive(href: string) {
		return page.url.pathname === href || page.url.pathname.startsWith(`${href}/`);
	}

	onMount(async () => {
		const { worlds } = await loadWorlds();
		worldCount = worlds.length;
	});
</script>

<svelte:head>
	<title>vux</title>
</svelte:head>

<div class="shell">
	<aside class="rail">
		<div class="brand"><span class="brand-mark">V</span><span>vux</span></div>

		<div class="space-card">
			<span class="space-eyebrow">Space</span>
			<b>Dozer</b>
			<span class="space-meta">
				{worldCount === null ? 'loading worlds…' : `${worldCount} world${worldCount === 1 ? '' : 's'} · private`}
			</span>
		</div>

		<nav aria-label="Workspace navigation">
			<p class="nav-label">Workspace</p>
			{#each nav as item}
				<a class="nav-item" class:active={isActive(item.href)} href={item.href}>
					<span>{item.icon}</span>{item.label}
				</a>
			{/each}
		</nav>

		<div class="profile">
			<span class="avatar">OP</span>
			<span><b>Operator</b><small>Local session</small></span>
		</div>
	</aside>

	<div class="shell-main">
		{@render children()}
	</div>
</div>
