<script lang="ts">
	// The donor's Quiet changes chip and toggles (components/QuietChanges.tsx): which quiet changes the diff hides, and
	// how many lines that hides in the files read so far. The server classifies; this only chooses the filter.
	// Its key, `w`, lives here too, so every screen that shows the chip has it.
	import { appearance, saveAppearance, toggleQuiet, type Quiet } from '#lib/diff.svelte.ts';
	import { review } from '#lib/review.svelte.ts';
	import { btn, Checkbox } from '@anvil/design-system';

	const kinds: { key: keyof Quiet; label: string }[] = [
		{ key: 'whitespace', label: 'Hide whitespace-only changes' },
		{ key: 'formatting', label: 'Hide formatting-only changes' },
		{ key: 'comments', label: 'Hide comment-only changes' },
		{ key: 'imports', label: 'Hide import-only changes' }
	];
	const on = $derived(Object.values(appearance.quiet).some(Boolean));
	const hidden = $derived(Object.values(review.files).reduce((n, f) => n + (f.noise?.hiddenLines ?? 0), 0));
	const quietFiles = $derived(Object.values(review.files).filter((f) => f.noise?.allHidden).length);

	function set(key: keyof Quiet, value: boolean) {
		appearance.quiet[key] = value;
		saveAppearance();
	}

	let chip = $state<HTMLElement>();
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

<details bind:this={chip} class="relative" data-testid="quiet-chip">
	<summary class="{btn('ghost')} cursor-pointer list-none tabular-nums" title="Quiet changes (w)">
		Quiet · {on ? `${hidden.toLocaleString()} ${hidden === 1 ? 'line' : 'lines'}` : 'off'}
	</summary>
	<div
		class="absolute right-0 z-30 mt-1 flex w-72 flex-col gap-2 rounded-md border border-border bg-popover p-3 text-[length:var(--type-caption)] text-popover-foreground shadow-md"
	>
		<p class="font-medium">Quiet changes</p>
		{#each kinds as k (k.key)}
			{@const covered = k.key === 'whitespace' && appearance.quiet.formatting}
			<Checkbox full class={covered ? 'text-muted-foreground' : ''} checked={covered || appearance.quiet[k.key]} disabled={covered} onchange={(on: boolean) => set(k.key, on)}>
				{k.label}
				{#if covered}<span class="ml-auto">Included in formatting</span>{/if}
			</Checkbox>
		{/each}
		{#if quietFiles}<p class="text-muted-foreground">{quietFiles} {quietFiles === 1 ? 'file is' : 'files are'} only quiet changes</p>{/if}
		<p class="text-muted-foreground">Press <kbd>w</kbd> to show or hide them all.</p>
	</div>
</details>
