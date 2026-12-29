<script lang="ts">
	// A pull request of the Overview's lanes, on a phone: what it is and what it waits for, all written out, then what can be
	// done from here. Merge and Snooze show under the desktop's conditions.
	import { PhoneRow, PhoneSheet, phone, type Tone } from '@anvil/design-system';
	import PhoneSnooze from '#lib/PhoneSnooze.svelte';
	import PhoneQuickMerge from './PhoneQuickMerge.svelte';
	import type { OverviewPage, Row } from './state.svelte.ts';

	let { page, row: r }: { page: OverviewPage; row: Row } = $props();

	const member = $derived(r.source.member);
	/** A base-branch row (its own title) is about the branch, not the merged PR: nothing to snooze. */
	const snoozes = $derived(!r.source.title && !!member);
	const merges = $derived(r.source.canMerge && !!member);
	let snoozing = $state(false);
	const TAGS: Partial<Record<Tone, Parameters<typeof phone.tag>[0]>> = { ok: 'ok', warn: 'warn', danger: 'danger', info: 'info', review: 'info' };
	const sub = $derived([`#${r.number}`, r.repo, r.person, ...(r.notes ?? [])].filter(Boolean).join(' · '));
</script>

<li class="border-b border-border" data-testid="overview-row" data-url={r.url}>
	<div class="[&>a]:border-b-0"><PhoneRow title={r.title} {sub} href={r.href} /></div>
	<div class="flex flex-col gap-2 px-4 pb-3 font-sans text-[13px] leading-[1.4] text-muted-foreground [overflow-wrap:anywhere]">
		{#if r.reasons.length}<p class="flex flex-wrap gap-1.5">{#each r.reasons as reason (reason.label)}<span class={phone.tag(TAGS[reason.tone])}>{reason.label}</span>{/each}</p>{/if}
		<p>{r.waiting} · {r.waitingTitle}</p>
		{#if r.stale}<p class="text-[var(--ds-warning)]">{r.stale.label}: {r.stale.title}</p>{/if}
		{#if r.link || merges || snoozes}
			<div class="flex flex-wrap gap-2">
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo -->
				{#if r.link}<a href={r.link} target="_blank" rel="noreferrer" class={phone.btn('default', true)}>Open the failing job ↗</a>{/if}
				{#if merges && member}<PhoneQuickMerge {member} />{/if}
				{#if snoozes && member}
					<button
						type="button"
						class={phone.btn('default', true)}
						aria-label="Snooze #{r.number}…"
						onclick={() => {
							void page.loadPresets(member);
							snoozing = true;
						}}>Snooze…</button
					>
				{/if}
			</div>
		{/if}
	</div>
	<PhoneSheet title="Snooze #{r.number}" flush bind:open={snoozing}>
		{#if snoozing && member}
			{#if page.error}<p role="alert" class="px-4 py-2 text-[14px] text-[var(--ds-danger)]">{page.error}</p>{/if}
			<PhoneSnooze presets={page.presets} onsnooze={(until: bigint, on: string[]) => page.snooze(member, until, on)} />
		{/if}
	</PhoneSheet>
</li>
