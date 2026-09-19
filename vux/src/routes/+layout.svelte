<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { loadWorlds } from '$lib/api/build';

	let { children } = $props();

	const nav = [
		{ href: '/worlds', label: 'Worlds', icon: '◈' },
		{ href: '/upload', label: 'Sources', icon: '↥' },
		{ href: '/build', label: 'Pipeline', icon: '▣' },
		{ href: '/facts', label: 'Facts', icon: '◇' },
		{ href: '/search', label: 'Explore', icon: '⌕' },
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

		<div class="investigation-shortcut"><p class="nav-label">Investigation preview</p><a href="/search">◈ &nbsp; YZY launch study</a><small>Synthetic data · local drafts</small></div>

		<div class="profile">
			<span class="avatar">OP</span>
			<span><b>Operator</b><small>Local session</small></span>
		</div>
	</aside>

	<div class="shell-main">
		{@render children()}
	</div>
</div>

<style>
.investigation-shortcut{margin-top:30px;padding:0 10px}.investigation-shortcut .nav-label{margin-left:0;font-size:9px}.investigation-shortcut a{display:block;text-decoration:none;color:#b5c3db;font-size:12px;margin:13px 0 6px}.investigation-shortcut small{color:var(--muted-low);font-size:10px}@media(max-width:1040px){.investigation-shortcut{display:none}}
</style>
