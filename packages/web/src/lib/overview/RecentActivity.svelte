<script lang="ts">
	// Recent issues beside the Activity feed, both newest first, as the server sent them.
	import { resolve } from '$app/paths';
	import { PaneTitle, toneText } from '@anvil/design-system';
	import type { DashboardActivity, DashboardIssue } from '../../client/anvil/v1/overview_pb.ts';
	import { DashboardSubject } from '../../client/anvil/v1/overview_pb.ts';
	import { short } from '../duration.ts';
	import { activityVerb, issueStateTone } from '../overview.ts';

	let { issues, activity, nowMs }: { issues: DashboardIssue[]; activity: DashboardActivity[]; nowMs: number } = $props();

	const card = 'overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
	const row = 'flex h-8 min-w-0 items-center gap-2 px-3 font-sans text-[12.5px]';
	const empty = 'px-3 py-2 font-sans text-[12px] text-muted-foreground';
	const href = (path: '/local/issue' | '/local/goal', id: string) => `${resolve(path)}?${new URLSearchParams({ id })}`;
	const date = (ms: bigint) => new Date(Number(ms)).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
	const subject = (a: DashboardActivity) =>
		a.subject === DashboardSubject.ISSUE ? href('/local/issue', a.subjectId) : href('/local/goal', a.subjectId);
	const kind = (a: DashboardActivity) =>
		a.subject === DashboardSubject.ISSUE ? 'issue' : a.subject === DashboardSubject.PR ? 'PR of' : 'goal';
	const who = (w: string) => (w === 'reader' ? 'You' : w.length > 12 ? `session ${w.slice(0, 8)}` : w);
</script>

<div class="grid gap-3 lg:grid-cols-2">
	<section class={card} aria-label="Recent issues">
		<PaneTitle title="Recent issues" />
		<ul class="m-0 list-none p-0">
			{#each issues as i (i.id)}
				{@const st = issueStateTone(i.state)}
				<li data-testid="recent-issue">
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route -->
					<a class="{row} hover:bg-muted" href={href('/local/issue', i.id)}>
						<span class="flex-none {toneText(st.tone)}" title={st.word}>●</span><span class="sr-only">{st.word}</span>
						{#if i.key}<span class="flex-none font-mono text-muted-foreground">{i.key}</span>{/if}
						<span class="min-w-0 flex-1 truncate">{i.title}</span>
						<span class="flex-none text-muted-foreground tabular-nums">{date(i.createdMs)}</span>
					</a>
				</li>
			{:else}
				<li class={empty}>No issues yet.</li>
			{/each}
		</ul>
	</section>
	<section class={card} aria-label="Activity">
		<PaneTitle title="Activity" />
		<ul class="m-0 list-none p-0">
			{#each activity as a, i (i)}
				<li class={row} data-testid="activity">
					<span class="flex-none text-foreground">{who(a.who)}</span>
					<span class="flex-none text-muted-foreground">{activityVerb(a.what)}</span>
					<span class="flex-none text-muted-foreground">{kind(a)}</span>
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- subject() resolves the route -->
					<a class="min-w-0 flex-1 truncate hover:underline" href={subject(a)}>{a.key ? `${a.key} ` : ''}{a.title}</a>
					<span class="flex-none text-muted-foreground tabular-nums">{short(nowMs - Number(a.atMs))} ago</span>
				</li>
			{:else}
				<li class={empty}>Nothing recorded yet.</li>
			{/each}
		</ul>
	</section>
</div>
