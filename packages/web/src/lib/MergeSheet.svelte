<script lang="ts">
	// The merge confirmation (donor components/PrActions.tsx) as a sheet: style, commit title and message, and whether
	// the branch goes after. Opened from the PR's inspector and the Overview's Merge rows. Forgejo writes its own title
	// and message when they are left empty.
	import { ConnectError } from '@connectrpc/connect';
	import { Button, CheckboxField, SelectField, Sheet, TextArea, TextField, btn } from '@anvil/design-system';
	import { untrack } from 'svelte';
	import { pr } from '#lib/api.ts';
	import type { PrActions } from '../client/anvil/v1/pr_pb.ts';

	let {
		open = $bindable(false),
		prRef,
		actions,
		headSha,
		auto = false,
		ondone
	}: {
		open?: boolean;
		prRef: { owner: string; repo: string; index: number };
		actions: PrActions;
		/** The head the reader looked at; Anvil refuses the merge when the PR has moved since. */
		headSha: string;
		/** Merge when checks succeed instead of now. */
		auto?: boolean;
		ondone: (a: PrActions) => void;
	} = $props();

	// The form's id, so the footer's submit reaches it; unique per sheet (the Overview has one per row).
	const uid = $props.id();
	const form = `merge-${uid}`;
	let method = $state('merge');
	let title = $state('');
	let message = $state('');
	/** Edit commit message is unfolded. */
	let editing = $state(false);
	let deleteBranch = $state(false);
	let busy = $state(false);
	let error = $state('');

	// Each opening starts afresh: the repository's default style and branch choice, no message, no error.
	$effect(() => {
		if (!open) return;
		untrack(() => {
			method = actions.methods[0]?.id ?? 'merge';
			deleteBranch = actions.deleteBranchDefault;
			title = '';
			message = '';
			editing = false;
			error = '';
		});
	});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			const r = await pr.runPrAction({ pr: prRef, kind: auto ? 'auto-merge' : 'merge', headSha, method, title, message, deleteBranch });
			if (r.actions) {
				open = false;
				ondone(r.actions);
			}
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<Sheet bind:open title={auto ? 'Merge when checks succeed' : 'Merge'} label="Merge #{prRef.index}">
	<form id={form} class="flex flex-col gap-3" onsubmit={submit} data-testid="merge-panel">
		<SelectField label="Merge style" bind:value={method} options={actions.methods.map((m) => ({ value: m.id, label: m.label }))} />
		{#if method !== 'rebase' && method !== 'fast-forward-only'}
			<!-- Optional, as on Forgejo's page: left closed and empty, Forgejo writes its own title and message. -->
			<details class="font-sans text-[12px]" bind:open={editing}>
				<summary class="cursor-pointer text-muted-foreground hover:text-foreground">Edit commit message</summary>
				<div class="mt-2 flex flex-col gap-2">
					<TextField label="Commit title" bind:value={title} placeholder="Forgejo's default" />
					<TextArea label="Commit message" rows={3} bind:value={message} placeholder="Forgejo's default" />
				</div>
			</details>
		{/if}
		<CheckboxField label="Delete {actions.headBranch} after merging" bind:checked={deleteBranch} />
		{#if error}<p role="alert" class="m-0 font-sans text-[12px] text-[var(--ds-danger)]">{error}</p>{/if}
	</form>
	{#snippet footer()}
		<Button onclick={() => (open = false)}>Cancel</Button>
		<button type="submit" {form} class={btn('primary')} disabled={busy}>{auto ? 'Merge when checks succeed' : 'Confirm merge'}</button>
	{/snippet}
</Sheet>
