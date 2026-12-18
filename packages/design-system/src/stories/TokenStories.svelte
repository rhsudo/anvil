<script lang="ts">
	// The tokens of Anvil's one (dark) theme: tokens.css overridden by theme.css; this page only shows what the
	// components read, so a drift is visible before it reaches a screen.
	import { Badge } from '../index.ts';

	const colours: { name: string; css: string; note: string }[] = [
		{ name: 'background', css: '--background', note: 'the canvas' },
		{ name: 'card', css: '--card', note: 'the control surface' },
		{ name: 'sidebar', css: '--sidebar', note: 'the sidebar and title bar' },
		{ name: 'popover', css: '--popover', note: 'menus and sheets' },
		{ name: 'foreground', css: '--foreground', note: 'reading text' },
		{ name: 'muted-foreground', css: '--muted-foreground', note: 'meta and captions' },
		{ name: 'border', css: '--border', note: 'every hairline' },
		{ name: 'primary', css: '--primary', note: 'the one filled control' },
		{ name: 'ring', css: '--ring', note: 'focus and links' },
		{ name: 'success', css: '--color-success', note: 'additions, open, approved' },
		{ name: 'danger', css: '--color-danger', note: 'deletions, closed, failing' },
		{ name: 'warning', css: '--color-warning', note: 'stale, churn, attention' },
		{ name: 'info', css: '--color-info', note: 'merged, review' }
	];

	const type: { name: string; css: string; use: string }[] = [
		{ name: 'type-title', css: '--type-title', use: 'the one page title on screen' },
		{ name: 'type-body', css: '--type-body', use: 'reading text' },
		{ name: 'type-control', css: '--type-control', use: 'buttons, table cells, labels' },
		{ name: 'type-caption', css: '--type-caption', use: 'data, chrome, status' },
		{ name: 'type-chat', css: '--type-chat', use: 'chat and diff file paths' },
		{ name: 'type-code', css: '--type-code', use: 'diff and logs' }
	];

	const families: { name: string; css: string; use: string; sample: string }[] = [
		{ name: 'font-sans', css: '--font-sans', use: 'reading text: titles, descriptions, chat, settings', sample: 'The quick brown fox reviews a pull request.' },
		{ name: 'font-mono', css: '--font-mono', use: 'chrome and data: captions, headers, badges, paths, numbers', sample: 'QUEUE · rh/anvil#70 · 27 m' },
		{ name: 'font-code', css: '--font-code', use: 'code you read: diffs, code blocks, logs, the terminal', sample: 'export const a = 2; // 0O 1lI {}' }
	];

	const scale: { name: string; css: string; use: string }[] = [
		{ name: 'radius', css: '--ds-radius', use: 'every control and surface' },
		{ name: 'row-h', css: '--ds-row-h', use: 'a data row' },
		{ name: 'bar-h', css: '--ds-bar-h', use: 'title bar and tab strip' },
		{ name: 'tool-h', css: '--ds-tool-h', use: 'a screen toolbar' },
		{ name: 'status-h', css: '--ds-status-h', use: 'the status bar' },
		{ name: 'sidebar-w', css: '--ds-sidebar-w', use: 'the persistent sidebar' },
		{ name: 'rail-w', css: '--ds-rail-w', use: 'the collapsed rail' },
		{ name: 'inspector-w', css: '--ds-inspector-w', use: 'a PR inspector' },
		{ name: 'tree-w', css: '--ds-tree-w', use: 'the changed-file tree' },
		{ name: 'motion', css: '--ds-motion', use: 'chrome transitions' },
		{ name: 'ease', css: '--ds-ease', use: 'the one curve' }
	];
</script>

<div class="flex flex-col gap-8">
	<section class="flex flex-col gap-3 border-b border-border pb-8">
		<h2 class="m-0 font-sans text-[15px] font-semibold">Colour</h2>
		<p class="m-0 max-w-[70ch] font-sans text-[12px] leading-[1.5] text-muted-foreground">
			Anvil is dark only. The palette is the app's dark “review workbench” tokens from
			<code class="font-mono">packages/web/src/tokens.css</code>, darkened and neutralised in
			<code class="font-mono">theme.css</code>; the components read semantic names only.
		</p>
		<div class="grid gap-2 min-[900px]:grid-cols-2">
			{#each colours as colour (colour.name)}
				<div class="flex items-center gap-3 rounded-[var(--ds-radius)] border border-border p-2">
					<span class="size-9 flex-none rounded-[var(--ds-radius)] border border-border" style:background={`var(${colour.css})`}></span>
					<div class="min-w-0">
						<div class="font-mono text-[12px]">{colour.name}</div>
						<div class="font-sans text-[12px] text-muted-foreground">{colour.note}</div>
					</div>
				</div>
			{/each}
		</div>
	</section>

	<section class="flex flex-col gap-3 border-b border-border pb-8">
		<h2 class="m-0 font-sans text-[15px] font-semibold">Status tones</h2>
		<p class="m-0 max-w-[70ch] font-sans text-[12px] leading-[1.5] text-muted-foreground">
			Each tone carries a word or a glyph; colour never stands alone. The washes are the host's opaque status surfaces,
			so they stay legible on layered panels.
		</p>
		<div class="flex flex-wrap items-center gap-2">
			<Badge tone="open">open</Badge>
			<Badge tone="draft">draft</Badge>
			<Badge tone="merged">merged</Badge>
			<Badge tone="closed">closed</Badge>
			<Badge tone="warn">stale</Badge>
			<Badge tone="danger">2 failing</Badge>
			<Badge tone="info">note</Badge>
			<Badge tone="ok">6/6</Badge>
			<Badge tone="review">review</Badge>
			<Badge tone="muted">not reviewed</Badge>
		</div>
	</section>

	<section class="flex flex-col gap-3 border-b border-border pb-8">
		<h2 class="m-0 font-sans text-[15px] font-semibold">Type</h2>
		<p class="m-0 max-w-[70ch] font-sans text-[12px] leading-[1.5] text-muted-foreground">
			Three families, one job each: reading text is sans; chrome and data are mono (nav captions, column headers, badges,
			status bar, paths, numbers), which keeps 12px chrome legible; code you read is the editor's font. Nothing else gets
			mono.
		</p>
		<div class="flex flex-col gap-2">
			{#each families as entry (entry.name)}
				<div class="flex items-baseline gap-4">
					<span class="w-32 flex-none font-mono text-[11px] text-muted-foreground">{entry.name}</span>
					<span style:font-family={`var(${entry.css})`} class="text-[13px]">{entry.sample}</span>
					<span class="ml-auto font-sans text-[12px] text-muted-foreground">{entry.use}</span>
				</div>
			{/each}
		</div>
		<div class="flex flex-col gap-2">
			{#each type as entry (entry.name)}
				<div class="flex items-baseline gap-4">
					<span class="w-32 flex-none font-mono text-[11px] text-muted-foreground">{entry.name}</span>
					<span style:font-size={`var(${entry.css})`} class="font-sans">The quick brown fox reviews a pull request.</span>
					<span class="ml-auto font-sans text-[12px] text-muted-foreground">{entry.use}</span>
				</div>
			{/each}
		</div>
	</section>

	<section class="flex flex-col gap-3">
		<h2 class="m-0 font-sans text-[15px] font-semibold">Desktop scale</h2>
		<p class="m-0 max-w-[70ch] font-sans text-[12px] leading-[1.5] text-muted-foreground">
			Compact tiers, not a fluid marketing page: 40px rows, 38px bars, 36px toolbars, 24px status. The values live in
			<code class="font-mono">packages/design-system/src/theme.css</code>.
		</p>
		<div class="grid gap-2 min-[900px]:grid-cols-2">
			{#each scale as entry (entry.name)}
				<div class="flex items-center gap-3 rounded-[var(--ds-radius)] border border-border p-2">
					<span class="h-6 flex-none rounded-[var(--ds-radius)] bg-primary" style:width={`var(${entry.css})`}></span>
					<div class="min-w-0">
						<div class="font-mono text-[12px]">{entry.name}</div>
						<div class="font-sans text-[12px] text-muted-foreground">{entry.use}</div>
					</div>
				</div>
			{/each}
		</div>
	</section>
</div>
