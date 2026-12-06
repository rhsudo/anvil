<script lang="ts">
	// Settings: one centred column of sections, each a captioned panel of rows (label and help left, control right); Save
	// sits in the toolbar. The caller supplies the fields, as rows; this component owns the rhythm.
	import type { Snippet } from 'svelte';
	import type { SettingsSection } from '../types.ts';

	let {
		sections,
		children
	}: { sections: SettingsSection[]; children: Snippet<[SettingsSection]> } = $props();
</script>

<div class="min-h-0 overflow-y-auto px-6 pb-12 pt-5">
	<div class="mx-auto grid max-w-[760px] content-start gap-7">
		{#each sections as section (section.title)}
			<section class="grid gap-2">
				<div class="grid gap-1 px-1">
					<h2 class="m-0 font-mono text-[11px] font-medium uppercase leading-none tracking-[.08em] text-muted-foreground">{section.title}</h2>
					{#if section.description}
						<p class="m-0 font-sans text-[12px] leading-[1.5] text-muted-foreground">{section.description}</p>
					{/if}
				</div>
				<div class="rounded-[var(--ds-radius)] border border-border bg-card px-4">
					{@render children(section)}
				</div>
			</section>
		{/each}
	</div>
</div>
