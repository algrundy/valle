<script lang="ts">
	let { section, title, subtitle }: { section: string; title: string; subtitle: string } = $props();
</script>

<header class="studio-heading">
	<div>
		<div class="studio-eyebrow">INVESTIGATION / {section}</div>
		<h1>{title}</h1>
		<p>{subtitle}</p>
	</div>
	<span class="demo-label"><i></i> Interactive preview</span>
</header>
<nav class="journey" aria-label="Investigation workflow">
	{#each [{ path: '/upload', name: 'Sources', step: '01', section: 'Sources' }, { path: '/facts', name: 'Fact map', step: '02', section: 'Fact map' }, { path: '/build', name: 'Pipeline', step: '03', section: 'Pipeline' }, { path: '/search', name: 'Explore', step: '04', section: 'Explore' }] as item}
		<a
			href={item.path}
			class:current={section === item.section}
			aria-current={section === item.section ? 'page' : undefined}
			><span>{item.step}</span>{item.name}<b>↗</b></a
		>
	{/each}
</nav>
