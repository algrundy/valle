<script lang="ts">
	import type { TableViewEnvelope } from './contracts';
	let { view }: { view: TableViewEnvelope } = $props();
	let sortKey = $state('confidence');
	let descending = $state(true);
	let selectedRow = $state('');
	let rows = $derived([...view.data.rows].sort((a,b) => {
		const av=a.values[sortKey], bv=b.values[sortKey];
		const result = typeof av === 'number' && typeof bv === 'number' ? av-bv : String(av).localeCompare(String(bv));
		return descending ? -result : result;
	}));
	function sort(key:string) { if (sortKey===key) descending=!descending; else { sortKey=key; descending=false; } }
</script>

<section class="result-surface table-surface">
	<header class="surface-heading">
		<div><span class="eyebrow">Table view</span><h2>{view.title}</h2><p>{view.subtitle}</p></div>
		<div class="surface-meta"><b>{view.data.rows.length} rows</b><span>Evidence required</span></div>
	</header>
	<div class="result-table-wrap">
		<table class="result-table">
			<thead><tr>{#each view.data.columns as column}<th><button onclick={() => sort(column.key)}>{column.label}{sortKey===column.key ? (descending?' ↓':' ↑') : ''}</button></th>{/each}<th>Evidence</th></tr></thead>
			<tbody>{#each rows as row}<tr class:selected={selectedRow===row.id} onclick={() => selectedRow=row.id}>{#each view.data.columns as column}<td>{#if column.kind==='confidence'}<span class="confidence-pill">{Math.round(Number(row.values[column.key])*100)}%</span>{:else}{row.values[column.key]}{/if}</td>{/each}<td><button class="evidence-link">{row.evidenceIds.length} source{row.evidenceIds.length === 1 ? '' : 's'} →</button></td></tr>{/each}</tbody>
		</table>
	</div>
	<footer class="table-footer"><span>Selected: {selectedRow}</span><button>Open supporting evidence</button></footer>
</section>
