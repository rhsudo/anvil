<script lang="ts">
	// The Overview's quick Merge on a Ready row (donor OverviewPage.tsx): reads what the PR allows now, then the same
	// confirmation as the PR's Summary. The row leaves the lane when the queue next syncs.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { secondary, tones } from '#lib/ui.ts';
	import { prParams } from '#lib/links.ts';
	import MergePanel from '#lib/MergePanel.svelte';
	import type { PullRequest } from '../client/anvil/v1/queue_pb.ts';
	import type { PrActions } from '../client/anvil/v1/pr_pb.ts';

	let { member }: { member: PullRequest } = $props();

	let actions = $state<PrActions>();
	let open = $state(false);
	let note = $state('');
	const prRef = $derived.by(() => {
		const p = prParams(member.repo, member.number);
		return { owner: p.owner, repo: p.repo, index: member.number };
	});

	async function start() {
		open = !open;
		note = '';
		if (!open) return;
		try {
			actions = (await pr.getPrActions({ pr: prRef })).actions;
		} catch (e) {
			note = ConnectError.from(e).rawMessage;
		}
	}
</script>

<div class="relative shrink-0">
	<button type="button" class={secondary} aria-expanded={open} onclick={start}>Merge</button>
	{#if open}
		<div class="absolute right-0 z-10 mt-1 w-80">
			{#if note}
				<p role="status" class="rounded-md border bg-card p-3 text-[length:var(--type-control)]">{note}</p>
			{:else if actions?.blocked.merge}
				<p role="status" class="rounded-md border bg-card p-3 text-[length:var(--type-control)] {tones.warning}">{actions.blocked.merge}</p>
			{:else if actions}
				<MergePanel
					{prRef}
					{actions}
					headSha={member.headSha}
					ondone={(a: PrActions) => {
						actions = a;
						open = false;
					}}
					oncancel={() => (open = false)}
				/>
			{/if}
		</div>
	{/if}
</div>
