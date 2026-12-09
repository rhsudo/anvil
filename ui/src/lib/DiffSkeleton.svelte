<!-- The Changes tab's shape while a review is read: the file tree and a few file cards as placeholders. -->
<script lang="ts">
	import { PaneTitle, Skeleton, Spinner } from '@anvil/design-system';

	let { label }: { label: string } = $props();
</script>

<div class="grid min-h-0 flex-1 grid-cols-[var(--ds-tree-w)_1px_minmax(0,1fr)]" data-testid="diff-skeleton">
	<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
		<PaneTitle title="Files" />
		<div class="flex flex-col gap-3 p-3">
			{#each { length: 3 }, i (i)}<Skeleton lines={4} class={i ? 'pl-4' : ''} />{/each}
		</div>
	</div>
	<div class="bg-border"></div>
	<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
		<PaneTitle title="Diff">
			<span class="flex items-center gap-2 font-sans text-[12px] tracking-normal normal-case text-muted-foreground"><Spinner {label} />{label}…</span>
		</PaneTitle>
		<div class="flex flex-col gap-4 overflow-hidden">
			{#each { length: 3 }, i (i)}
				<section class="border border-black/40">
					<div class="flex h-[38px] items-center border-b border-black/40 bg-[var(--ds-panel)] px-3"><Skeleton class="w-[45%]" /></div>
					<Skeleton lines={i === 1 ? 4 : 7} class="p-4" />
				</section>
			{/each}
		</div>
	</div>
</div>
