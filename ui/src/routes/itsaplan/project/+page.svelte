<!--
	One itsaplan project, read-only: its board (each column with its issues), then its initiatives, cycles and docs.
	Refetched when the project's board or docs change in itsaplan (WatchItsaplan). An issue or a doc opens in Anvil.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { Banner, Badge, PaneTitle, Toolbar, paneTitle } from '@anvil/design-system';
	import { itsaplan as api } from '#lib/api.ts';
	import { reason, watchItsaplan } from '#lib/itsaplan.svelte.ts';
	import type { GetProjectResponse } from '../../../client/anvil/v1/itsaplan_pb.ts';

	const key = $derived(page.url.searchParams.get('key') ?? '');
	let got = $state<GetProjectResponse>();
	let error = $state('');

	async function load(key: string) {
		try {
			got = await api.getProject({ key });
			error = '';
		} catch (e) {
			error = reason(e);
		}
	}

	$effect(() => {
		if (!key) return;
		void load(key);
	});
	// Once the project's id is known: its board and its docs.
	const id = $derived(got?.project?.id ?? 0n);
	$effect(() => {
		if (!id) return;
		const stop = new AbortController();
		void watchItsaplan([`board:${id}`, `documents:${id}`], () => void load(key), stop.signal);
		return () => stop.abort();
	});
	const issuesIn = (column: bigint) => got?.issues.filter((i) => i.columnId === column) ?? [];
	const issueHref = (id: bigint) => `${resolve('/itsaplan/issue')}?id=${id}`;
</script>

<svelte:head><title>{got?.project?.name ?? 'Project'} · itsaplan · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.project?.name ?? key} sub={got?.project?.key ?? ''} />
	<div class="min-h-0 overflow-auto">
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#if got}
			<section aria-label="Board" class="overflow-x-auto">
				<div class="grid min-w-[720px] auto-cols-[minmax(200px,1fr)] grid-flow-col">
					{#each got.columns as col, i (col.id)}
						<section class="flex min-w-0 flex-col {i ? 'border-l border-[var(--ds-line)]' : ''}" aria-label={col.name}>
							<h2 class={paneTitle}>{col.name} <span class="text-[var(--ds-meta)]">{issuesIn(col.id).length}</span></h2>
							<ul class="m-0 grid list-none content-start gap-2 p-2">
								{#each issuesIn(col.id) as issue (issue.id)}
									<li class="grid gap-1 rounded-[var(--ds-radius)] border border-border bg-card p-2.5" data-testid="itsaplan-card">
										<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueHref() resolves the route; only the query differs -->
										<a class="font-sans text-[13px] leading-snug font-medium text-foreground hover:underline" href={issueHref(issue.id)}>{issue.title}</a>
										<span class="flex items-center gap-2 font-mono text-[11px] text-muted-foreground"
											>{issue.identifier}{#if issue.assignee}<span>· {issue.assignee}</span>{/if}</span
										>
									</li>
								{/each}
							</ul>
						</section>
					{/each}
				</div>
			</section>
			<div class="grid grid-cols-3 border-t border-border">
				<section aria-label="Initiatives">
					<PaneTitle title="Initiatives" count={got.initiatives.length} />
					<ul class="m-0 list-none p-0">
						{#each got.initiatives as x (x.id)}
							<li class="flex items-center gap-2 border-b border-[var(--ds-line)] px-3 py-1.5 font-sans text-[13px]">{x.name}<Badge tone="draft">{x.status}</Badge></li>
						{/each}
					</ul>
				</section>
				<section aria-label="Cycles" class="border-l border-[var(--ds-line)]">
					<PaneTitle title="Cycles" count={got.cycles.length} />
					<ul class="m-0 list-none p-0">
						{#each got.cycles as x (x.id)}
							<li class="flex items-center gap-2 border-b border-[var(--ds-line)] px-3 py-1.5 font-sans text-[13px]">{x.name}<Badge tone="draft">{x.status}</Badge></li>
						{/each}
					</ul>
				</section>
				<section aria-label="Docs" class="border-l border-[var(--ds-line)]">
					<PaneTitle title="Docs" count={got.documents.length} />
					<ul class="m-0 list-none p-0">
						{#each got.documents as d (d.id)}
							<li class="border-b border-[var(--ds-line)]">
								<a class="block px-3 py-1.5 font-sans text-[13px] text-foreground hover:bg-muted" href="{resolve('/itsaplan/doc')}?project={encodeURIComponent(key)}&id={d.id}">{d.title}</a>
							</li>
						{/each}
					</ul>
				</section>
			</div>
		{/if}
	</div>
</div>
