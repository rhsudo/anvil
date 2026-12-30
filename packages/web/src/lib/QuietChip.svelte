<script lang="ts">
	// The donor's Quiet changes chip and toggles (components/QuietChanges.tsx): how much the diff hides, as one choice and
	// as its switches, how many lines that hides in the files read so far, and the list of everything hidden. The server
	// classifies; this only chooses the filter.
	// Its key, `w`, lives here too, so every screen that shows the chip has it.
	import { hides, LEVELS, levelOf, QUIET_KINDS, type Quiet } from '#lib/appearance.ts';
	import type { HiddenOf } from '#lib/changes/hidden.svelte.ts';
	import HiddenList from '#lib/changes/HiddenList.svelte';
	import { appearance, saveAppearance, toggleQuiet } from '#lib/diff.svelte.ts';
	import { review } from '#lib/review.svelte.ts';
	import { btn, Checkbox, SegmentedControl } from '@anvil/design-system';

	let { of }: { of: HiddenOf } = $props();

	const on = $derived(Object.values(appearance.quiet).some(Boolean));
	const hidden = $derived(Object.values(review.files).reduce((n, f) => n + (f.noise?.hiddenLines ?? 0), 0));
	const level = $derived(levelOf(appearance.quiet));

	function set(key: keyof Quiet, value: boolean) {
		appearance.quiet[key] = value;
		saveAppearance();
	}

	let chip = $state<HTMLElement>();
	let open = $state(false);
	function onkeydown(e: KeyboardEvent) {
		// A page keeps its tabs mounted: only the chip of the tab that shows answers, or two would undo each other.
		if (e.key !== 'w' || e.ctrlKey || e.metaKey || e.altKey || !chip?.offsetParent) return;
		// A switch takes no text: the key works right after a click on one.
		if ((e.target as HTMLElement | null)?.closest('input:not([type=checkbox]), textarea, select, [contenteditable]')) return;
		toggleQuiet();
		e.preventDefault();
	}
</script>

<svelte:window {onkeydown} />

<details bind:this={chip} bind:open class="relative" data-testid="quiet-chip">
	<summary class="{btn('ghost')} cursor-pointer list-none tabular-nums" title="Quiet changes (w)">
		Quiet · {on ? `${hidden.toLocaleString()} ${hidden === 1 ? 'line' : 'lines'}` : 'off'}
	</summary>
	<div
		class="absolute right-0 z-30 mt-1 flex w-96 flex-col gap-2 rounded-md border border-border bg-popover p-3 text-[length:var(--type-caption)] text-popover-foreground shadow-md"
	>
		<p class="font-medium">How much to hide</p>
		<div class="self-start">
			<SegmentedControl
				label="How much to hide"
				value={level.id}
				items={[...LEVELS]}
				onchange={(id) => {
					const chosen = LEVELS.find((l) => l.id === id);
					if (!chosen) return;
					appearance.quiet = { ...chosen.quiet };
					saveAppearance();
				}}
			/>
		</div>
		<p class="text-muted-foreground">{level.label}: {level.says}</p>
		{#each QUIET_KINDS as k (k.key)}
			{@const covered = k.key === 'whitespace' && appearance.quiet.formatting}
			<Checkbox full class={covered ? 'text-muted-foreground' : ''} checked={hides(appearance.quiet, k.key)} disabled={covered} onchange={(on: boolean) => set(k.key, on)}>
				{k.label}
				{#if covered}<span class="ml-auto">Included in formatting</span>{/if}
			</Checkbox>
		{/each}
		<p class="text-muted-foreground">Press <kbd>w</kbd> to show or hide them all.</p>
		{#if open}<HiddenList {of} />{/if}
	</div>
</details>
