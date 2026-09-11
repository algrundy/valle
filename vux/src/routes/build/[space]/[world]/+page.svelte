<script lang="ts">
	import { page } from '$app/state';
	import BuilderWorkspace from '$lib/builder/BuilderWorkspace.svelte';

	let spaceId = $derived(page.params.space ?? '');
	let compositionId = $derived(page.params.world ?? 'untitled');

	function titleFrom(id: string): string {
		return id
			.split(/[-_]/)
			.filter(Boolean)
			.map((part, index) => (index === 0 ? part.charAt(0).toUpperCase() + part.slice(1) : part))
			.join(' ');
	}
</script>

<BuilderWorkspace
	{spaceId}
	{compositionId}
	breadcrumb={`Worlds / ${titleFrom(compositionId)} / System`}
	pageTitleSuffix="Build"
	emptyTitle={titleFrom(compositionId)}
/>
