<script lang="ts">
	import { page } from '$app/state';
	import BuilderWorkspace from '$lib/builder/BuilderWorkspace.svelte';

	let spaceId = $derived(page.params.space ?? '');
	// One fact-authoring composition per space. Facts are still ordinary
	// symbols in an ordinary composition — the same save/load/plan/commit
	// path as the system builder — so nothing here invents a second graph
	// format or a second server contract.
	const compositionId = 'facts';
</script>

<BuilderWorkspace
	{spaceId}
	{compositionId}
	breadcrumb={`Facts / ${spaceId}`}
	pageTitleSuffix="Facts"
	emptyTitle="Fact definitions"
	primaryAddLabel="＋ Add fact"
	primaryAddKindFilter="fact"
	secondaryAddLabel="＋ Add supporting piece"
/>
