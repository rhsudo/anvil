<!--
	The work queue: the issues the reader queued, per repository, in order. Its order is the priority: an agent takes the
	repository's first queued issue when its running one is done (the runner). Queue and Queue next are on an issue's
	page; here they move and leave. A running item stays until its goal is done or ended.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { Banner, EmptyState, IconButton, Toolbar, tag } from '@anvil/design-system';
	import { work } from '#lib/api.ts';
	import { WorkState, type WorkRepository } from '../../client/anvil/v1/work_pb.ts';

	let repositories = $state<WorkRepository[]>([]);
	let loaded = $state(false);
	let error = $state('');

	$effect(() => {
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of work.watchWork({}, { signal: stop.signal })) {
						repositories = r.repositories;
						loaded = true;
						error = '';
					}
				} catch (e) {
					if (stop.signal.aborted) return;
					error = ConnectError.from(e).rawMessage;
					await new Promise((r) => setTimeout(r, 2000));
				}
			}
		})();
		return () => stop.abort();
	});

	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	/** The queued items only: `to` counts among them (the running one is first and stays). */
	const queuedOf = (r: WorkRepository) => r.items.filter((i) => i.state === WorkState.QUEUED);
</script>

<Toolbar title="Work queue" />
{#if error}<Banner tone="danger">{error}</Banner>{/if}
<div class="flex flex-col gap-6 p-6">
	{#if loaded && !repositories.length}
		<EmptyState title="Nothing queued" text="Queue an issue from its page: an agent takes each repository's next one in turn." />
	{/if}
	{#each repositories as r (r.cwd)}
		{@const queued = queuedOf(r)}
		<section aria-label={r.name} data-testid="work-repository" class="flex flex-col rounded-[var(--ds-radius)] border border-border">
			<h2 class="m-0 border-b border-border px-4 py-2 text-[15px] font-semibold" title={r.cwd}>{r.name}</h2>
			<ol class="m-0 list-none p-0">
				{#each r.items as item (item.issueId)}
					{@const at = queued.indexOf(item)}
					<li data-testid="work-item" class="flex h-10 items-center gap-3 border-b border-border/50 px-4 last:border-b-0">
						<span class="w-6 text-right font-mono text-[11px] text-muted-foreground">{item.state === WorkState.RUNNING ? '▶' : at + 1}</span>
						<a class="min-w-0 flex-1 truncate" href="{resolve('/local/issue')}?id={item.issueId}">{item.title}</a>
						{#if item.key}<span class="font-mono text-[11px] text-muted-foreground">{item.key}</span>{/if}
						{#if item.state === WorkState.RUNNING}
							<span class={tag}>running</span>
							{#if item.goalId}<a class="text-[length:var(--type-control)]" href="{resolve('/local/goal')}?id={item.goalId}">Goal</a>{/if}
						{:else}
							<IconButton icon="arrow-up" label="Move {item.title} up" disabled={at === 0} onclick={() => act(() => work.moveWork({ issueId: item.issueId, to: at - 1 }))} />
							<IconButton icon="arrow-down" label="Move {item.title} down" disabled={at === queued.length - 1} onclick={() => act(() => work.moveWork({ issueId: item.issueId, to: at + 1 }))} />
							<IconButton icon="trash" label="Remove {item.title} from the queue" onclick={() => act(() => work.removeWork({ issueId: item.issueId }))} />
						{/if}
					</li>
				{/each}
			</ol>
		</section>
	{/each}
</div>
