<script lang="ts">
	// Copies `text` to the clipboard; its glyph turns to a check for a moment. Copyable places it; a code block gets one too.
	import { focusRing, motion } from '../classes.ts';
	import Icon from './Icon.svelte';

	let { text, label = 'Copy', class: className = '' }: { text: () => string; label?: string; class?: string } = $props();

	let done = $state(false);
	let timer: ReturnType<typeof setTimeout> | undefined;
	async function copy() {
		await navigator.clipboard.writeText(text());
		done = true;
		clearTimeout(timer);
		timer = setTimeout(() => (done = false), 1500);
	}
</script>

<button type="button" class="inline-grid size-7 place-items-center rounded-[var(--ds-radius)] border border-border bg-secondary shadow-sm {motion} {focusRing} hover:bg-accent active:bg-muted {done ? 'text-[var(--ds-success)]' : 'text-foreground'} {className}" aria-label={done ? 'Copied' : label} title={done ? 'Copied' : label} onclick={copy}>
	<Icon name={done ? 'check' : 'copy'} size={13} />
</button>
