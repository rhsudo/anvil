<!--
	A session's Cancel. While it builds a group, Cancel drops that group's work: it is named for it, and asks first. While
	its goal can start, it asks too, saying what stays.
-->
<script lang="ts">
	import { btn, press, Sheet, type ButtonVariant } from '@anvil/design-system';
	import { actionsOf, cancelQuestion } from './terminal/actions.ts';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		s,
		act,
		variant = 'default',
		disabled = false
	}: {
		s: TerminalSession;
		/** Runs the call, showing its error where the caller shows its own. */
		act: (call: () => Promise<unknown>) => Promise<unknown>;
		variant?: ButtonVariant;
		disabled?: boolean;
	} = $props();

	/** What the reader was asked, kept while the sheet is open: Anvil refuses its group when another runs by then. */
	let asked = $state<ReturnType<typeof cancelQuestion>>();
	let open = $state(false);
	const cancel = async (group: number) => {
		const call = actionsOf(s).cancel;
		if (call) await act(() => call(group));
	};
</script>

<button
	type="button"
	class={btn(variant)}
	{disabled}
	onclick={press(async () => {
		asked = cancelQuestion(s);
		if (asked) open = true;
		else await cancel(0);
	})}>{s.group ? `Cancel group ${s.group}` : 'Cancel'}</button
>
<Sheet bind:open title={asked?.title ?? ''}>
	<div class="flex flex-col gap-3 font-sans text-[13px] whitespace-normal">
		<p class="m-0">{asked?.says}</p>
		{#if asked?.drops.length}
			<ul class="m-0 list-disc pl-5">
				{#each asked.drops as d (d)}<li>{d}</li>{/each}
			</ul>
		{/if}
		<p class="m-0 text-muted-foreground">{asked?.note}</p>
	</div>
	{#snippet footer()}
		<button type="button" class={btn()} onclick={() => (open = false)}>{asked?.keep}</button>
		<button
			type="button"
			class={btn('danger')}
			onclick={press(async () => {
				if (asked) await cancel(asked.group);
				open = false;
			})}>{asked?.go}</button
		>
	{/snippet}
</Sheet>
