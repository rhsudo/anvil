<script lang="ts">
	// The merge confirmation (donor components/PrActions.tsx): style, commit title and message, and whether the branch
	// goes after. Used on the PR's Summary and on the Overview's Merge rows. Forgejo writes its own title and message
	// when they are left empty.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { field, ghost, label, primary, tones } from '#lib/ui.ts';
	import type { PrActions } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		actions,
		headSha,
		auto = false,
		ondone,
		oncancel
	}: {
		prRef: { owner: string; repo: string; index: number };
		actions: PrActions;
		/** The head the reader looked at; Anvil refuses the merge when the PR has moved since. */
		headSha: string;
		/** Merge when checks succeed instead of now. */
		auto?: boolean;
		ondone: (a: PrActions) => void;
		oncancel: () => void;
	} = $props();

	// The repository's default style first; the panel is mounted afresh each time it opens.
	// svelte-ignore state_referenced_locally
	let method = $state(actions.methods[0]?.id ?? 'merge');
	let title = $state('');
	let message = $state('');
	// svelte-ignore state_referenced_locally
	let deleteBranch = $state(actions.deleteBranchDefault);
	let busy = $state(false);
	let error = $state('');

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			const r = await pr.runPrAction({ pr: prRef, kind: auto ? 'auto-merge' : 'merge', headSha, method, title, message, deleteBranch });
			if (r.actions) ondone(r.actions);
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<form class="flex flex-col gap-2 rounded-md border bg-card p-3" onsubmit={submit} data-testid="merge-panel">
	<label class="flex flex-col gap-1">
		<span class={label}>Merge style</span>
		<select class={field} bind:value={method}>
			{#each actions.methods as m (m.id)}<option value={m.id}>{m.label}</option>{/each}
		</select>
	</label>
	{#if method !== 'rebase' && method !== 'fast-forward-only'}
		<!-- Optional, as on Forgejo's page: left closed and empty, Forgejo writes its own title and message. -->
		<details class="text-[length:var(--type-control)]">
			<summary class="cursor-pointer text-muted-foreground hover:text-foreground">Edit commit message</summary>
			<div class="mt-2 flex flex-col gap-2">
				<label class="flex flex-col gap-1">
					<span class={label}>Commit title</span>
					<input class={field} bind:value={title} placeholder="Forgejo's default" />
				</label>
				<label class="flex flex-col gap-1">
					<span class={label}>Commit message</span>
					<textarea class={field} rows="3" bind:value={message} placeholder="Forgejo's default"></textarea>
				</label>
			</div>
		</details>
	{/if}
	<label class="flex items-center gap-2 text-[length:var(--type-control)]">
		<input type="checkbox" bind:checked={deleteBranch} /> Delete {actions.headBranch} after merging
	</label>
	{#if error}<p role="alert" class="text-[length:var(--type-control)] {tones.danger}">{error}</p>{/if}
	<div class="flex gap-2">
		<button type="submit" class={primary} disabled={busy}>{auto ? 'Merge when checks succeed' : 'Confirm merge'}</button>
		<button type="button" class={ghost} onclick={oncancel}>Cancel</button>
	</div>
</form>
