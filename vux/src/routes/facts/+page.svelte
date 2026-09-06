<script lang="ts">
	// There is no dedicated FactsService yet — facts are asserted and
	// superseded through Valang's `facts` plane (see FactMutationManifest
	// in the valang crate) and read back through QueryService, which the
	// Search page already exercises. This page is an honest placeholder
	// until a browsing/mutation API exists for the fact plane specifically.
</script>

<svelte:head>
	<title>Facts · vux</title>
</svelte:head>

<div class="page facts-page">
	<header class="page-header">
		<span class="eyebrow">Dozer</span>
		<h1>Facts</h1>
		<p>
			Facts are asserted, superseded, and retracted through Valang's fact plane and read back
			through queries. There's no dedicated browsing API for the fact plane yet — in the
			meantime, query results already surface facts in
			<a href="/search">Search</a>, including their evidence and confidence.
		</p>
	</header>

	<div class="fact-actions">
		<dl>
			<dt>assert</dt>
			<dd>Record a new fact from evidence.</dd>
			<dt>supersede</dt>
			<dd>Revise a fact — corrections are new revisions, never overwrites.</dd>
			<dt>retract</dt>
			<dd>Withdraw a fact that no longer holds.</dd>
		</dl>
	</div>
</div>

<style>
	.facts-page { max-width: 760px; margin: 0 auto; padding: 40px 32px 60px; }
	.eyebrow { color: var(--muted); font-size: 11px; text-transform: uppercase; letter-spacing: 0.12em; }
	h1 { margin: 8px 0 10px; font-family: Georgia, serif; font-size: 30px; font-weight: 500; }
	.page-header p { margin: 0; color: var(--muted); font-size: 13px; line-height: 1.7; }
	.page-header a { color: #91a1ff; }
	.fact-actions { margin-top: 32px; padding: 20px; border: 1px solid var(--line); border-radius: 14px; background: var(--ink); }
	.fact-actions dl { margin: 0; }
	.fact-actions dt { font-family: ui-monospace, monospace; color: #91a1ff; font-size: 12px; }
	.fact-actions dd { margin: 3px 0 14px; color: var(--muted); font-size: 12px; }
	.fact-actions dd:last-child { margin-bottom: 0; }
</style>
