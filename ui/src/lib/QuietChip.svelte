<script lang="ts">
	// The donor's Quiet changes chip and toggles (components/QuietChanges.tsx): which quiet changes the diff hides, and
	// how many lines that hides in the files read so far. The server classifies; this only chooses the filter.
	import { appearance, saveAppearance, type Quiet } from '#lib/diff.svelte.ts';
	import { review } from '#lib/review.svelte.ts';
	import { btn } from '@anvil/design-system';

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
</script>

<details class="relative" data-testid="quiet-chip">
	<summary class="{btn('ghost')} cursor-pointer list-none tabular-nums" title="Quiet changes (w)">
		Quiet · {on ? `${hidden.toLocaleString()} ${hidden === 1 ? 'line' : 'lines'}` : 'off'}
	</summary>
	<div
		class="absolute right-0 z-30 mt-1 flex w-72 flex-col gap-2 rounded-md border border-border bg-popover p-3 text-[length:var(--type-caption)] text-popover-foreground shadow-md"
	>
		<p class="font-medium">Quiet changes</p>
		{#each kinds as k (k.key)}
			{@const covered = k.key === 'whitespace' && appearance.quiet.formatting}
			<label class="flex items-center gap-2 {covered ? 'text-muted-foreground' : ''}">
				<input
					type="checkbox"
					class="accent-[color:var(--primary)]"
					checked={covered || appearance.quiet[k.key]}
					disabled={covered}
					onchange={(e) => set(k.key, e.currentTarget.checked)}
				/>
				{k.label}
				{#if covered}<span class="ml-auto">Included in formatting</span>{/if}
			</label>
		{/each}
		{#if quietFiles}<p class="text-muted-foreground">{quietFiles} {quietFiles === 1 ? 'file is' : 'files are'} only quiet changes</p>{/if}
		<p class="text-muted-foreground">Press <kbd>w</kbd> to show or hide them all.</p>
	</div>
</details>
