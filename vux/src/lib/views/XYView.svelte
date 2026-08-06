<script lang="ts">
	import type { XYViewEnvelope } from './contracts';
	let { view }: { view: XYViewEnvelope } = $props();
	let selectedIndex = $state(0);
	const width = 760, height = 350, left = 58, top = 24, right = 24, bottom = 48;
	let allValues = $derived(view.data.series.flatMap((series) => series.points.map((point) => point.y)));
	let max = $derived(Math.max(...allValues) * 1.08);
	const x = (index: number) => left + index * ((width - left - right) / (view.data.series[0].points.length - 1));
	const y = (value: number) => top + (height - top - bottom) * (1 - value / max);
	const path = (points: Array<{ y: number }>) => points.map((point, index) => `${index ? 'L' : 'M'} ${x(index)} ${y(point.y)}`).join(' ');
</script>

<section class="result-surface xy-surface">
	<header class="surface-heading">
		<div><span class="eyebrow">XY analysis</span><h2>{view.title}</h2><p>{view.subtitle}</p></div>
		<div class="chart-legend">{#each view.data.series as series, index}<span><i class:secondary={index === 1}></i>{series.label}</span>{/each}</div>
	</header>
	<div class="chart-wrap">
		<svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={view.title}>
			{#each [0, .25, .5, .75, 1] as tick}
				<line class="grid-line" x1={left} x2={width-right} y1={top+(height-top-bottom)*tick} y2={top+(height-top-bottom)*tick} />
				<text class="axis-label" x={left-10} y={top+(height-top-bottom)*tick+4}>{Math.round(max*(1-tick))}</text>
			{/each}
			{#each view.data.series[0].points as point, index}
				<text class="x-label" x={x(index)} y={height-18}>{point.x}</text>
				<rect class="hit-area" role="button" tabindex="0" aria-label={`Select ${point.x}`} x={x(index)-25} y={top} width="50" height={height-top-bottom} onclick={() => selectedIndex=index} onkeydown={(event) => { if (event.key === 'Enter' || event.key === ' ') selectedIndex=index; }} />
			{/each}
			{#each view.data.series as series, seriesIndex}
				<path class="series-line" class:secondary={seriesIndex === 1} d={path(series.points)} />
				{#each series.points as point, index}<circle class="series-point" class:secondary={seriesIndex === 1} class:selected={index === selectedIndex} cx={x(index)} cy={y(point.y)} r={index === selectedIndex ? 6 : 3} />{/each}
			{/each}
		</svg>
	</div>
	<div class="chart-selection">
		<span>{view.data.series[0].points[selectedIndex].x}</span>
		{#each view.data.series as series}<div><b>{series.label}</b><strong>{series.points[selectedIndex].y} {series.unit}</strong></div>{/each}
		<p>Revenue rose while operating cash flow declined across the selected period.</p>
	</div>
</section>
