<!-- A session's Cancel. While it builds a group, Cancel drops that group's work: it is named for it, and asks first. -->
<script lang="ts">
	import { btn, Sheet, type ButtonVariant } from '@anvil/design-system';
	import { terminal } from './api.ts';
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

	/** The group the reader was asked about, kept while the sheet is open: Anvil refuses it when another runs by then. */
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
		if (!s.group) return void cancel(0);
		asked = s.group;
		open = true;
	}}>{s.group ? `Cancel group ${s.group}` : 'Cancel'}</button
>
<Sheet bind:open title="Cancel group {asked}?">
	<div class="flex flex-col gap-3 font-sans text-[13px] whitespace-normal">
		<p class="m-0">This drops the group's work:</p>
		<ul class="m-0 list-disc pl-5">
			<li>every commit and uncommitted change made since it started</li>
			<li>its ticked steps ({ticked} of {s.steps.length})</li>
			<li>the worktree, its branch, its pull request and this session, unless an earlier group shares the worktree</li>
		</ul>
		<p class="m-0 text-muted-foreground">Anvil saves the work as a patch first. To restart the CLI and keep the work, use Restart.</p>
	</div>
	{#snippet footer()}
		<button type="button" class={btn()} onclick={() => (open = false)}>Keep group</button>
		<button
			type="button"
			class={btn('danger')}
			onclick={() => {
				open = false;
				void cancel(asked);
			}}>Cancel group {asked}</button
		>
	{/snippet}
</Sheet>
