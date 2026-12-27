<script lang="ts">
	// The Overview's quick Merge on a Ready row (donor OverviewPage.tsx): reads what the PR allows now, then the same
	// merge sheet as the PR's inspector. The row leaves the lane when the queue next syncs.
	import { ConnectError } from '@connectrpc/connect';
	import { Button, Sheet } from '@anvil/design-system';
	import { pr } from '#lib/api.ts';
	import { prParams } from '#lib/links.ts';
	import MergeSheet from '#lib/MergeSheet.svelte';
	import type { PullRequest } from '../client/anvil/v1/queue_pb.ts';
	import { MergeForm } from '#lib/pr/actions.svelte.ts';
	import type { PrActions } from '../client/anvil/v1/pr_pb.ts';

	let { member }: { member: PullRequest } = $props();

	let actions = $state<PrActions>();
	/** Why it cannot merge now: Forgejo's reason, or the read that failed. */
	let note = $state('');
	let noting = $state(false);
	const prRef = $derived.by(() => {
		const p = prParams(member.repo, member.number);
		return { owner: p.owner, repo: p.repo, index: member.number };
	});

	const form = new MergeForm(
		() => ({ prRef, actions, headSha: member.headSha }),
		(a) => (actions = a)
	);

	async function start() {
		note = '';
		try {
			actions = (await pr.getPrActions({ pr: prRef })).actions;
			note = actions?.blocked.merge ?? '';
		} catch (e) {
			note = ConnectError.from(e).rawMessage;
		}
		if (note) noting = true;
		else form.start();
	}
</script>

<div class="shrink-0">
	<Button onclick={start}>Merge</Button>
	<MergeSheet {form} />
	<Sheet bind:open={noting} title="Merge" label="Merge #{member.number}">
		<p role="status" class="m-0 font-sans text-[12px]">{note}</p>
		{#snippet footer()}<Button onclick={() => (noting = false)}>Close</Button>{/snippet}
	</Sheet>
</div>
