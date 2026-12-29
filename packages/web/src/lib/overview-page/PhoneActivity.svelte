<script lang="ts">
	// The Overview's Activity on a phone: recent issues, then what happened, both newest first, as the server sent them.
	import { PhoneRow, phone } from '@anvil/design-system';
	import { short } from '#lib/duration.ts';
	import { activityVerb, issueStateTone } from '#lib/overview.ts';
	import type { OverviewPage } from './state.svelte.ts';
	import { day, issueHref, subjectHref, subjectKind, who } from './words.ts';

	let { page }: { page: OverviewPage } = $props();
	const empty = 'px-4 pb-3 font-sans text-[14px] text-muted-foreground';
</script>

<section aria-label="Recent issues">
	<div class={phone.caption}><h2 class={phone.heading}>Recent issues</h2></div>
	<ul>
		{#each page.d?.recentIssues ?? [] as i (i.id)}
			{@const st = issueStateTone(i.state)}
			<li data-testid="recent-issue"><PhoneRow title={i.title} sub={[i.key, st.word, day(i.createdMs)].filter(Boolean).join(' · ')} dot={st.tone} href={issueHref(i.id)} /></li>
		{:else}
			<li class={empty}>{page.d ? 'No issues yet.' : 'Loading…'}</li>
		{/each}
	</ul>
</section>
<section aria-label="Activity">
	<div class={phone.caption}><h2 class={phone.heading}>Activity</h2></div>
	<ul>
		{#each page.d?.activity ?? [] as a, i (i)}
			<li data-testid="activity">
				<PhoneRow title="{a.key ? `${a.key} ` : ''}{a.title}" sub="{who(a.who)} {activityVerb(a.what)} {subjectKind(a)} · {short(page.nowMs - Number(a.atMs))} ago" href={subjectHref(a)} />
			</li>
		{:else}
			<li class={empty}>{page.d ? 'Nothing recorded yet.' : 'Loading…'}</li>
		{/each}
	</ul>
</section>
