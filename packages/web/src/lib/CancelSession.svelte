<!--
	A session's Cancel. While it builds a group, Cancel drops that group's work: it is named for it, and asks first. While
	its goal can start, it asks too, saying what stays.
-->
<script lang="ts">
	import { btn, Sheet, type ButtonVariant } from '@anvil/design-system';
	import { terminal } from './api.ts';
	import { startOf } from './terminals.svelte.ts';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		s,
		act,
		variant = 'default',
		disabled = false
	}: {
		s: TerminalSession;
		/** Runs the call, showing its error where the caller shows its own. */
		act: (call: () => Promise<unknown>) => unknown;
		variant?: ButtonVariant;
		disabled?: boolean;
	} = $props();

	/** The group the reader was asked about (0: none, its goal can start), kept while the sheet is open: Anvil refuses it when another runs by then. */
	let asked = $state(0);
	let open = $state(false);
	const ticked = $derived(s.steps.filter((x) => x.doneMs).length);
	const cancel = (group: number) => act(() => terminal.cancelSession({ id: s.id, group }));
</script>

<button
	type="button"
	class={btn(variant)}
	{disabled}
	onclick={() => {
		if (!s.group && !startOf(s)) return void cancel(0);
		asked = s.group;
		open = true;
	}}>{s.group ? `Cancel group ${s.group}` : 'Cancel'}</button
>
<Sheet bind:open title={asked ? `Cancel group ${asked}?` : 'Cancel this session?'}>
	<div class="flex flex-col gap-3 font-sans text-[13px] whitespace-normal">
		{#if asked}
			<p class="m-0">This drops the group's work:</p>
			<ul class="m-0 list-disc pl-5">
				<li>every commit and uncommitted change made since it started</li>
				<li>its ticked steps ({ticked} of {s.steps.length})</li>
				<li>the worktree, its branch, its pull request and this session, unless an earlier group shares the worktree</li>
			</ul>
			<p class="m-0 text-muted-foreground">Anvil saves the work as a patch first. To restart the CLI and keep the work, use Restart.</p>
		{:else}
			<p class="m-0">This session ends. Its goal, the goal's plan and its place in the work queue stay.</p>
			<p class="m-0 text-muted-foreground">Starting the goal later makes a new session, without this conversation, unless you Resume this one first.</p>
		{/if}
	</div>
	{#snippet footer()}
		<button type="button" class={btn()} onclick={() => (open = false)}>{asked ? 'Keep group' : 'Keep session'}</button>
		<button
			type="button"
			class={btn('danger')}
			onclick={() => {
				open = false;
				void cancel(asked);
			}}>{asked ? `Cancel group ${asked}` : 'Cancel session'}</button
		>
	{/snippet}
</Sheet>
