<script lang="ts">
	import type { DocumentViewEnvelope } from './contracts';
	let { view }: { view: DocumentViewEnvelope } = $props();
	let selectedEvidence = $state('');

	function marked(text: string, highlights: NonNullable<(typeof view.data.blocks)[number]['highlights']> = []) {
		let output = text;
		for (const highlight of highlights) {
			output = output.replace(highlight.phrase, `<mark class="${highlight.tone}">${highlight.phrase}</mark>`);
		}
		return output;
	}
</script>

<section class="result-surface document-surface">
	<header class="surface-heading">
		<div><span class="eyebrow">Document view</span><h2>{view.title}</h2><p>{view.subtitle}</p></div>
		<div class="surface-meta"><b>{view.data.source}</b><span>{view.data.documentType} · {view.data.pageCount} pages</span></div>
	</header>
	<div class="document-layout">
		<div class="document-page">
			<div class="page-label">Page 42 of {view.data.pageCount}</div>
			{#each view.data.blocks as block}
				{#if block.kind === 'heading'}<h3>{block.text}</h3>{/if}
				{#if block.kind === 'paragraph'}
					<p>{@html marked(block.text ?? '', block.highlights)}</p>
				{/if}
				{#if block.kind === 'table' && block.rows}
					<table class="document-table"><tbody>{#each block.rows as row, index}<tr class:header-row={index === 0}>{#each row as cell}<td>{cell}</td>{/each}</tr>{/each}</tbody></table>
				{/if}
			{/each}
		</div>
		<aside class="document-findings">
			<span class="eyebrow">Evidence anchors</span>
			{#each view.data.anchors as anchor}
				<button class:active={selectedEvidence === anchor.id} onclick={() => selectedEvidence = anchor.id}>
					<span>p. {anchor.page}</span><b>{anchor.label}</b><small>{anchor.id}</small>
				</button>
			{/each}
			<div class="advisory-note"><b>Advisory</b><p>Compensation increased while cash conversion weakened. Review the retention award and related-person disclosure together.</p></div>
		</aside>
	</div>
</section>
