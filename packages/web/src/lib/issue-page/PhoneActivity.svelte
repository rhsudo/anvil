<!--
	An issue's activity on a phone: proposals, the conversation, every change and the comments, with the desktop's choices.
	Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { Icon, phone, toneText } from '@anvil/design-system';
	import { fences } from '#lib/diagrams/fences.ts';
	import { short } from '#lib/duration.ts';
	import { ICONS, STATE_TONES, STATE_WORDS, isComment } from './activity.ts';
	import type { IssuePage } from './state.svelte.ts';

	let { view }: { view: IssuePage } = $props();

	const when = (at: number) => new Date(at).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
	const quiet = 'text-[13px] text-muted-foreground';
	const written = 'whitespace-pre-wrap [overflow-wrap:anywhere]';
</script>

{#snippet time(at: number)}<time class="{quiet} whitespace-nowrap" datetime={new Date(at).toISOString()}>{when(at)}</time>{/snippet}

{#snippet copy(text: string, what: string)}
	<button type="button" class="{phone.iconBtn} -my-2.5 -mr-2.5 text-muted-foreground" aria-label={view.copied === text ? 'Copied' : `Copy the ${what}`} onclick={() => view.copy(text)}><Icon name={view.copied === text ? 'check' : 'copy'} size={18} /></button>
{/snippet}

{#snippet rendered(html: string)}
	<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
	<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html html}</div>
{/snippet}

<div class="grid gap-2.5 px-4 pb-3">
	<div class={phone.btns} role="group" aria-label="Activity shows">
		{#each view.views as v (v.id)}
			<button type="button" class={phone.btn(view.shows === v.id ? 'primary' : 'default', true)} aria-pressed={view.shows === v.id} onclick={() => (view.shows = v.id)}>{v.label} {v.count}</button>
		{/each}
	</div>
	<div class={phone.btns}>
		<button type="button" class={phone.btn(view.byState ? 'primary' : 'default', true)} aria-pressed={view.byState} onclick={() => (view.byState = !view.byState)}>By state</button>
		<button type="button" class={phone.btn('default', true)} onclick={() => (view.newest = !view.newest)}>{view.newest ? 'Newest first' : 'Oldest first'}</button>
	</div>
</div>

{#each view.groups as group (group.key)}
	{#if group.state}
		<!-- The state the issue was in while these happened: how long, and since when. -->
		<div class="flex flex-wrap items-center gap-x-2 border-t border-border px-4 pt-4 pb-2" data-testid="activity-state">
			<span class="{phone.dot(true)} {toneText(STATE_TONES[group.state] ?? 'muted')}"></span>
			<h3 class="font-[650]">{STATE_WORDS[group.state] ?? group.state}</h3>
			<span class={quiet}>{short((group.to || Date.now()) - group.from)} · {group.to ? `${when(group.from)} → ${when(group.to)}` : `since ${when(group.from)}`}</span>
		</div>
	{/if}
	<ol class="border-t border-border">
		{#each group.entries as entry, k (k)}
			<li class="border-b border-border px-4 py-3" data-testid="timeline-entry">
				{#if entry.kind === 'event'}
					<div class="flex items-start gap-3">
						{#if !isComment(entry)}<Icon name={ICONS[entry.action] ?? 'info'} size={18} class="mt-0.5 flex-none text-muted-foreground" />{/if}
						<p class="min-w-0 flex-1 text-[14px] [overflow-wrap:anywhere]"><b class="font-[650]">{entry.by}</b> {entry.text} {@render time(entry.at)}</p>
						{#if entry.body}{@render copy(entry.body, isComment(entry) ? 'comment' : 'text')}{/if}
					</div>
					{#if entry.html}
						<div class="pt-2">{@render rendered(entry.html)}</div>
					{:else if entry.body}
						<p class="{written} {isComment(entry) ? 'pt-2' : 'mt-2 rounded-[var(--ds-radius)] bg-muted px-3 py-2 text-[14px]'}">{entry.body}</p>
					{/if}
				{:else}
					<details>
						<summary class="flex min-h-11 cursor-pointer list-none items-center gap-2 [&::-webkit-details-marker]:hidden">
							<Icon name="file" size={18} class="flex-none text-muted-foreground" />
							<span class="min-w-0 flex-1 text-[14px]"><b class="font-[650]">{entry.kind === 'proposal' ? `Proposal ${entry.n}: ${entry.decision}` : 'Conversation'}</b> {entry.kind === 'proposal' ? entry.by : ''} {@render time(entry.at)}</span>
							<Icon name="chevron-down" size={18} class="flex-none text-muted-foreground" />
						</summary>
						<div class="flex justify-end py-2.5">{@render copy(entry.markdown, entry.kind)}</div>
						{@render rendered(entry.html)}
						{#if entry.kind === 'proposal' && entry.feedback}
							<div class="mt-3 flex items-start gap-2 rounded-[var(--ds-radius)] bg-muted px-3 py-2.5 text-[14px]"><p class="min-w-0 flex-1 {written}" data-testid="feedback">{entry.feedback}</p>{@render copy(entry.feedback, 'feedback')}</div>
						{/if}
					</details>
				{/if}
			</li>
		{:else}
			<li class="px-4 py-3 text-[14px] text-muted-foreground">Nothing yet.</li>
		{/each}
	</ol>
{:else}
	<p class="px-4 py-3 text-[14px] text-muted-foreground">Nothing yet.</p>
{/each}
{#if view.issue?.sessionId && !view.got?.stages.some((s) => s.stage === 'interview')}
	<p class="px-4 py-3 text-[14px] text-muted-foreground">The conversation is read from the session's transcript when the issue is saved.</p>
{/if}
