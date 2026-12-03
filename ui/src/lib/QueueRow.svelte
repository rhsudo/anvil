<script lang="ts">
	import { resolve } from '$app/paths';
	import { queue } from '#lib/api.ts';
	import { act } from '#lib/queue.svelte.ts';
	import type { QueueRow } from '../client/anvil/v1/queue_pb.ts';
	import { ghost, tones } from '#lib/ui.ts';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import { prParams } from '#lib/links.ts';
	import { ConnectError } from '@connectrpc/connect';

	let { row, starred, login }: { row: QueueRow; starred: boolean; login: string } = $props();

	const m = $derived(row.member!);
	const b = $derived(row.briefing);
	let open = $state(false);
	let briefError = $state('');
	async function brief() {
		try {
			await queue.brief({ url: m.url });
			briefError = '';
		} catch (e) {
			briefError = ConnectError.from(e).rawMessage;
		}
	}
	const checks = $derived(
		row.checks
			? row.checks.total
				? `${row.checks.passed}/${row.checks.total} checks` + (row.checks.failed ? `, ${row.checks.failed} failing` : '')
				: 'No checks'
			: ''
	);
</script>

<li class="flex items-start gap-3 border-b py-3 last:border-b-0" data-testid="queue-row" data-url={m.url}>
	<button
		type="button"
		class="text-lg leading-none {starred ? 'text-amber-500' : 'text-muted-foreground hover:text-foreground'}"
		aria-pressed={starred}
		aria-label={starred ? `Unstar #${m.number}` : `Star #${m.number}`}
		onclick={() =>
			act({ url: m.url, field: 'starred', value: !starred }, () =>
				queue.setStarred({ urls: [m.url], starred: !starred })
			)}>{starred ? '★' : '☆'}</button
	>
	<div class="min-w-0 flex-1">
		{#if row.unread}<span class="mr-1 inline-block size-2 rounded-full bg-sky-600 align-middle" title={row.unread} data-testid="unread"
				><span class="sr-only">{row.unread}</span></span
			>{/if}
		<a href={resolve('/pr/[owner]/[repo]/[index]', prParams(m.repo, m.number))} class="font-medium hover:underline">{m.title}</a>
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo, not an app route -->
		<a href={m.url} target="_blank" rel="noreferrer" class="text-muted-foreground hover:text-foreground" aria-label="Open #{m.number} in Forgejo">↗</a>
		<div class="mt-0.5 flex flex-wrap items-center gap-x-1.5 text-[length:var(--type-caption)] text-muted-foreground">
			#{m.number} · {m.repo} · {m.author} · {m.role}
			{#if m.isDraft}· draft{/if}
			· <span title={row.reviewStatus?.details} class={tones[row.reviewStatus?.tone ?? 'muted']}>{row.reviewStatus?.label}</span>
			{#if checks}· {checks}{/if}
			{#if row.conflict === 'conflicts'}· <strong class="text-destructive">Conflicts</strong>{/if}
			{#each m.labels.slice(0, 3) as label (label)}<span class="rounded-full border px-1.5">{label}</span>{/each}
		</div>
		<div class="mt-1 text-[length:var(--type-caption)]" data-testid="briefing">
			<button type="button" class="max-w-full truncate text-left text-muted-foreground hover:text-foreground" aria-expanded={open} onclick={() => (open = !open)}>
				{#if b?.status === 'generating'}Briefing…
				{:else if b?.status === 'queued'}Waiting to be briefed
				{:else if b?.status === 'failed'}<span class="text-destructive">Briefing failed</span>
				{:else if b?.summary}{#if b.stale}<span class="mr-1 rounded-full border px-1.5">out of date</span>{/if}{b.summary}
				{:else}No briefing{/if}
			</button>
			{#if open}
				<div class="mt-1 flex flex-col gap-1.5 rounded-md border bg-muted/30 p-2 text-[length:var(--type-control)]" data-testid="briefing-detail">
					{#if b?.summary}<p class="whitespace-pre-wrap">{b.summary}</p>{/if}
					{#if b?.error}<p class="text-destructive">{b.error}</p>{/if}
					{#if b?.systems.length}
						<div class="flex flex-wrap gap-1">{#each b.systems as sys (sys)}<span class="rounded-full border px-1.5 text-[length:var(--type-caption)]">{sys}</span>{/each}</div>
					{/if}
					{#if b?.priorities.length}
						<ul class="list-disc pl-5">{#each b.priorities as p (p)}<li>{p}</li>{/each}</ul>
					{/if}
					<div class="flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground">
						{#if b?.model}<span>Briefing model: {b.model}</span>{/if}
						<button type="button" class={ghost} disabled={b?.status === 'generating' || b?.status === 'queued'} onclick={brief}
							>{b?.summary || b?.error ? 'Brief again' : 'Brief'}</button
						>
						{#if briefError}<span role="alert" class="text-destructive">{briefError}</span>{/if}
					</div>
				</div>
			{/if}
		</div>
		{#if row.backLine}<div class="mt-1 text-[length:var(--type-caption)] text-sky-700 dark:text-sky-400">{row.backLine}</div>{/if}
	</div>
	<SnoozeMenu member={m} {login} />
	<button
		type="button"
		class={ghost}
		onclick={() => act({ url: m.url, field: 'muted', value: true }, () => queue.setMuted({ urls: [m.url], muted: true }))}
		>Mute</button
	>
</li>
