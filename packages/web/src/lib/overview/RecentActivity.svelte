<script lang="ts">
	// Recent issues beside the Activity feed, both newest first, as the server sent them.
	import { PaneTitle, toneText } from '@anvil/design-system';
	import type { DashboardActivity, DashboardIssue } from '../../client/anvil/v1/overview_pb.ts';
	import { short } from '../duration.ts';
	import { activityVerb, issueStateTone } from '../overview.ts';
	import { day, issueHref, subjectHref, subjectKind, who } from '../overview-page/words.ts';

	let { issues, activity, nowMs }: { issues: DashboardIssue[]; activity: DashboardActivity[]; nowMs: number } = $props();

	const card = 'overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
	const row = 'flex h-8 min-w-0 items-center gap-2 px-3 font-sans text-[12.5px]';
	const empty = 'px-3 py-2 font-sans text-[12px] text-muted-foreground';
</script>

<div class="grid gap-3 lg:grid-cols-2">
	<section class={card} aria-label="Recent issues">
		<PaneTitle title="Recent issues" />
		<ul class="m-0 list-none p-0">
			{#each issues as i (i.id)}
				{@const st = issueStateTone(i.state)}
				<li data-testid="recent-issue">
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueHref() resolves the route -->
					<a class="{row} hover:bg-muted" href={issueHref(i.id)}>
						<span class="flex-none {toneText(st.tone)}" title={st.word}>●</span><span class="sr-only">{st.word}</span>
						{#if i.key}<span class="flex-none font-mono text-muted-foreground">{i.key}</span>{/if}
						<span class="min-w-0 flex-1 truncate">{i.title}</span>
						<span class="flex-none text-muted-foreground tabular-nums">{day(i.createdMs)}</span>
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
					<span class="flex-none text-muted-foreground">{subjectKind(a)}</span>
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- subjectHref() resolves the route -->
					<a class="min-w-0 flex-1 truncate hover:underline" href={subjectHref(a)}>{a.key ? `${a.key} ` : ''}{a.title}</a>
					<span class="flex-none text-muted-foreground tabular-nums">{short(nowMs - Number(a.atMs))} ago</span>
				</li>
			{:else}
				<li class={empty}>Nothing recorded yet.</li>
			{/each}
		</ul>
	</section>
</div>
