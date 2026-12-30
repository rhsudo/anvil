<!--
	A goal work session's next step, in its header (its page and the console): where its goal is, linked, with Start goal
	and Add to queue while a group can start (Anvil's rule, pushed: startOf). Queued, the queue starts it, so it says that.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, press } from '@anvil/design-system';
	import { goalWords } from './board.ts';
	import { actionsOf } from './terminal/actions.ts';
	import { startOf } from './terminals.svelte.ts';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		s,
		act,
		disabled = false
	}: {
		s: TerminalSession;
		/** Runs the call, showing its error where the caller shows its own. */
		act: (call: () => Promise<unknown>) => Promise<unknown>;
		disabled?: boolean;
	} = $props();

	const start = $derived(startOf(s));
	const does = $derived(actionsOf(s));
	/** No group has run yet. */
	const fresh = $derived(start?.state === 'not_started');
	const link = 'text-[length:var(--type-control)] whitespace-nowrap underline';
</script>

{#if start}
	<a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(start.goalId)}">{fresh ? 'Goal ready · ' : 'Goal '}{goalWords(start.state)}{fresh ? '' : ` · group ${start.n} next`}</a>
	{#if start.queued}
		<a class={link} href={resolve('/work')}>In the work queue</a>
	{:else}
		<button type="button" class={btn('ghost')} {disabled} title="The work queue starts it at its turn" onclick={press(() => act(does.queue!))}>Add to queue</button>
		<button type="button" class={btn('primary')} {disabled} title="Goes on in this session" onclick={press(() => act(does.start!))}>{fresh ? 'Start' : 'Resume'} goal</button>
	{/if}
{/if}
