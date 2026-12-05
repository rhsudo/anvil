<script lang="ts">
	// Running terminal sessions, in the header beside the model queue: agents run outside that queue, so this is where
	// you see them. A dot when one wants you. Hidden when none run.
	import { resolve } from '$app/paths';
	import { sessions } from './terminals.svelte.ts';
	import { proposals } from './issues.svelte.ts';

	const running = $derived(sessions.list.filter((s) => s.running));
	const wanting = $derived(sessions.list.some((s) => s.attention));
</script>

{#if running.length}
	<a
		href="{resolve('/local')}#terminals"
		class="flex items-center gap-1.5 text-[length:var(--type-caption)] text-muted-foreground hover:text-foreground"
		data-testid="terminal-count"
		title="Terminal sessions running"
	>
		{#if proposals.list.length}<span class="size-2 rounded-full bg-amber-500" aria-label="A proposal waits for you"></span>
		{:else if wanting}<span class="size-2 rounded-full bg-amber-500" aria-label="A session wants you"></span>{/if}
		Terminals: {running.length}
	</a>
{/if}
