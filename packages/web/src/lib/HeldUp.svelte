<!--
	How merged work held up, on a goal's page and a bug's: five numbers, then the bugs traced to it and its reverts, each a
	link. A dash is a number nobody recorded: work built without a goal has no CI runs, findings or plan of its own.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { PanelSection, PhoneRow, phone as ui, StatTile } from '@anvil/design-system';
	import type { HeldUp } from '../client/anvil/v1/issue_pb.ts';
	import { prPage } from './goal-page/state.svelte.ts';

	let { heldUp, id = '', phone = false }: { heldUp: HeldUp; /** On a computer: what its fold is remembered by, one for each page. */ id?: string; phone?: boolean } = $props();

	const tiles = $derived([
		{ label: 'Bugs traced to it', value: heldUp.bugs.length },
		{ label: 'Reverts', value: heldUp.reverts.length },
		{ label: 'Failed CI runs', value: heldUp.failedCiRuns ?? '–' },
		{ label: 'Findings accepted', value: heldUp.findingsAccepted ?? '–' },
		{ label: 'Departures from the plan', value: heldUp.departures ?? '–' }
	]);
	const lines = $derived([
		...heldUp.bugs.map((b) => ({ id: b.id, title: b.title, sub: ['Bug', b.key].filter(Boolean).join(' · '), href: `${resolve('/local/issue')}?id=${encodeURIComponent(b.id)}` })),
		// The pull request it came through, or its commit's page; without a forge a commit has no page.
		...heldUp.reverts.map((r) => ({ id: r.sha, title: r.title, sub: `Revert · ${r.sha.slice(0, 10)} · ${r.date}`, href: r.url ? prPage(r.url) : undefined }))
	]);
</script>

{#snippet numbers()}
	<div class="grid grid-cols-2 gap-2">{#each tiles as t (t.label)}<StatTile {...t} />{/each}</div>
{/snippet}

<section aria-label="Held up after merge">
	{#if phone}
		<div class={ui.caption}><h2 class={ui.heading}>Held up after merge</h2></div>
		<div class="px-4 pt-1 pb-4">{@render numbers()}</div>
		{#each lines as l (l.id)}<div data-testid="held-up-line"><PhoneRow title={l.title} sub={l.sub} href={l.href} /></div>{/each}
	{:else}
		<PanelSection title="Held up after merge" {id}>
			{@render numbers()}
			{#if lines.length}
				<ul class="m-0 flex list-none flex-col gap-2 pl-0 text-[13px]">
					{#each lines as l (l.id)}
						<li class="flex min-w-0 flex-col" data-testid="held-up-line">
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- both hrefs above resolve their route -->
							{#if l.href}<a class="[overflow-wrap:anywhere] hover:underline" href={l.href}>{l.title}</a>{:else}<span class="[overflow-wrap:anywhere]">{l.title}</span>{/if}
							<span class="text-muted-foreground">{l.sub}</span>
						</li>
					{/each}
				</ul>
			{/if}
		</PanelSection>
	{/if}
</section>
