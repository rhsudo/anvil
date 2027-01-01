<script lang="ts">
	// The Checks tab on a computer: one card per check, with its steps and their logs. Its behaviour is checks/state.svelte.ts's.
	import { resolve } from '$app/paths';
	import { tail } from './tail.ts';
	import { TextField, btn, press, toneText } from '@anvil/design-system';
	import { Checks, about } from '#lib/checks/state.svelte.ts';
	import type { CheckStep, PrCheck } from '../client/anvil/v1/pr_pb.ts';
	import type { PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		updatedAt,
		selected,
		open,
		onselect,
		tally = $bindable('')
	}: {
		prRef: PrRef;
		updatedAt: string;
		/** The check in the URL (`?job=`); empty: the first listed. */
		selected: string;
		/** The tab is showing. */
		open: boolean;
		onselect: (id: string) => void;
		/** The tab's count ("5/6"), as the server words it. */
		tally?: string;
	} = $props();

	const tab = new Checks(() => ({ prRef, updatedAt, selected, open, ontally: (t) => (tally = t) }));
	const { now: checks, error, retry, acting, failed, live, runLine, listed, check, log, stepLogs, logError, took } = $derived(tab);

	const groupTone: Record<string, string> = { attention: toneText('danger'), running: toneText('warn'), passed: toneText('ok'), skipped: toneText('muted') };
	const groupIcon: Record<string, string> = { attention: '✕', running: '◷', passed: '✓', skipped: '–' };

	/** The check's header folds its steps; it stays as set while you switch checks. */
	let stepsOpen = $state(true);
	/** The open card's sticky header: an open step's row pins just under it. */
	let headHeight = $state(0);

	// Finished steps start closed; running and failed ones open. A click decides for that step until another check opens.
	let toggled = $state<Record<number, boolean>>({});
	const checkId = $derived(check?.id);
	$effect(() => {
		void checkId;
		toggled = {};
	});
	const expanded = (s: CheckStep) => toggled[s.number] ?? (s.group === 'running' || s.group === 'attention');

	const done = (c: PrCheck) => c.steps.filter((s) => s.group !== 'running').length;
	const pre = 'max-h-[840px] overflow-auto bg-muted p-4 font-code text-xs leading-relaxed';
</script>

{#snippet card(c: PrCheck)}
	{@const isOpen = c.id === check?.id && stepsOpen}
	<!-- One card per job; its header folds it. One is open at a time: its log is the one fetched. -->
	<li class="rounded-lg border {isOpen ? '' : 'hover:bg-accent/40'}" data-testid="check-row" data-check={c.id} data-state={c.group} aria-current={c.id === check?.id}>
		<!-- Sticky: a long log scrolls under the job's name, and a click on it folds the card back. -->
		<div
			bind:clientHeight={null, (h: number) => isOpen && (headHeight = h)}
			class="sticky top-0 z-[2] flex flex-wrap items-start justify-between gap-3 rounded-t-lg bg-background px-4 py-3 {isOpen ? 'border-b' : 'rounded-b-lg'}"
		>
			<button
				type="button"
				class="min-w-0 flex-1 text-left"
				aria-expanded={isOpen}
				onclick={() => {
					if (c.id === check?.id) stepsOpen = !stepsOpen;
					else {
						onselect(c.id);
						stepsOpen = true;
					}
				}}
			>
				<h2 class="m-0 flex items-center gap-2 text-[15px] font-semibold [overflow-wrap:anywhere]">
					<svg class="size-3.5 shrink-0 text-muted-foreground {isOpen ? '' : '-rotate-90'}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
					<span class={groupTone[c.group] ?? ''} aria-hidden="true">{groupIcon[c.group] ?? '?'}</span>{c.name}
					<span class="ml-auto pl-2 text-xs font-normal whitespace-nowrap text-muted-foreground tabular-nums"
						>{took(c)}</span
					>
				</h2>
				<p class="mt-1 mb-0 pl-[22px] text-xs text-muted-foreground">
					{about(c)}
				</p>
			</button>
			{#if c.canRerun}<button type="button" class={btn()} disabled={acting} onclick={press(() => tab.again(c))}>Run again</button>{/if}
			{#if tab.agents && c.canAskFix}<button type="button" class={btn()} disabled={acting} onclick={press(() => tab.askFix(c))}>Ask an agent to fix it</button>{/if}
			{#if tab.agents && c.fixSession}<a href="{resolve('/local/terminal')}?id={encodeURIComponent(c.fixSession)}" class={btn()}>Open the agent's session</a>{/if}
			{#if c.url}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the job on Forgejo, not an app route -->
				<a href={c.url} target="_blank" rel="noreferrer" class="text-xs underline underline-offset-3">Open in Forgejo ↗</a>
			{/if}
		</div>
		{#if failed && failed.id === c.id}<p class="px-4 py-2 text-[13px] text-[var(--ds-danger)]" role="alert">{failed.why}</p>{/if}
		{#if tab.agents && c.fixNote}<p class="px-4 py-2 text-[13px] text-muted-foreground" role="status">{c.fixNote}</p>{/if}
		{#if isOpen && check}
			<div class="min-w-0 p-4 text-sm leading-relaxed" data-testid="check-detail">
		{#if failed?.id !== check.id && check.group === 'attention' && check.noRerun}<p class="mb-3 text-[13px] text-muted-foreground" data-testid="no-rerun">{check.noRerun}</p>{/if}
		{#if check.kind === 'status'}
			<p>{check.description || 'No description reported.'}</p>
		{:else}
			<section aria-label="Job steps" data-testid="check-log" data-stored={log?.stored ?? false}>
				<h3 class="mb-2 flex flex-wrap items-baseline gap-x-3 font-semibold">
					Job steps
					{#if check.steps.length}<span class="text-xs font-normal text-muted-foreground">{done(check)} of {check.steps.length} complete</span>{/if}
				</h3>
				{#if logError}
					<p class="my-2 text-[13px] text-[var(--ds-danger)]" role="alert">
						{logError} <button type="button" class="underline underline-offset-3" onclick={retry}>Retry</button>
					</p>
				{:else if log?.refused}
					<p class="my-2 text-[13px] text-muted-foreground" role="status">{log.refused}</p>
				{/if}
				{#if !check.steps.length}
					<p class="text-[13px] text-muted-foreground">
						{check.group === 'running' ? 'Waiting for job steps.' : 'No job steps were reported.'}
					</p>
				{:else}
					<ol data-testid="check-steps">
						{#each check.steps as s (s.number)}
							{@const open = expanded(s)}
							<li class="border-b last:border-b-0" data-state={s.group}>
								<button
									type="button"
									class="grid w-full grid-cols-[16px_minmax(0,1fr)_auto_minmax(88px,auto)] items-center gap-2.5 px-3 py-2.5 text-left text-[13px] hover:bg-accent {s.group ===
									'running'
										? 'rounded-sm bg-accent'
										: 'bg-background'} {open ? 'sticky z-[1]' : ''}"
									style:top={open ? `${headHeight}px` : undefined}
									aria-expanded={open}
									onclick={() => (toggled[s.number] = !open)}
								>
									<span class="text-center {groupTone[s.group] ?? ''}" aria-hidden="true">{groupIcon[s.group] ?? '?'}</span>
									<span class="[overflow-wrap:anywhere] {s.group === 'running' ? 'font-semibold' : ''}">{s.name}</span>
									<span class="text-xs {s.group === 'attention' ? toneText('danger') : 'text-muted-foreground'}">{s.label}</span>
									<span class="text-right text-xs whitespace-nowrap text-muted-foreground tabular-nums"
										>{took(s) || '—'}</span
									>
								</button>
								{#if open && !log?.refused}
									<pre class="{pre} mx-3 mb-3" data-testid="step-log" use:tail>{stepLogs[s.number] ||
											(log ? 'No output.' : 'Loading log…')}</pre>
								{/if}
							</li>
						{/each}
					</ol>
				{/if}
				{#if log?.text}
					<!-- A log not split by step: a job without steps, or an earlier attempt. -->
					<pre class="{pre} mt-3" data-testid="whole-log" use:tail>{log.text}</pre>
				{/if}
			</section>
		{/if}
			</div>
		{/if}
	</li>
{/snippet}

{#snippet form(label: string)}
	{#if tab.form}
		<form class="grid max-w-[560px] gap-3 py-2" aria-label={label} onsubmit={press(tab.saveForm)} {@attach (el: HTMLFormElement) => el.querySelector('input')?.focus()}>
			<TextField label="Name" placeholder="Tests" autocomplete="off" bind:value={tab.form.name} />
			<TextField label="Command line" placeholder="just test" autocomplete="off" bind:value={tab.form.command} />
			{#if tab.refused}<p class="m-0 text-[13px] text-[var(--ds-danger)]" role="alert">{tab.refused}</p>{/if}
			<div class="flex gap-2">
				<button type="submit" class={btn('primary')} disabled={acting}>Save</button>
				<button type="button" class={btn()} disabled={acting} onclick={tab.closeForm}>Cancel</button>
			</div>
		</form>
	{/if}
{/snippet}

<div class="flex min-h-0 min-w-0 flex-1 flex-col" data-testid="checks">
	{#if prRef.local}
		<div class="mb-3 flex flex-wrap items-center gap-3">
			{#if live}
				<button type="button" class={btn()} disabled={acting} onclick={press(tab.stop)}>Stop</button>
			{:else}
				<button type="button" class={btn()} disabled={acting} onclick={press(tab.run)}>{checks?.stale ? 'Run again' : 'Run checks'}</button>
			{/if}
			{#if checks?.stale}<p class="m-0 text-[13px] text-muted-foreground" role="status">Ran on an earlier state of the files.</p>{/if}
			{#if runLine}<p class="m-0 text-[13px] text-muted-foreground" role="status" data-testid="run-state">{runLine}</p>{/if}
			{#if failed && !failed.id}<p class="m-0 text-[13px] text-[var(--ds-danger)]" role="alert">{failed.why}</p>{/if}
		</div>
	{/if}
	<!-- The commands and the checks scroll as one. The side padding keeps a focus ring from being cut off. -->
	<div class="-mx-1 min-h-0 flex-1 overflow-auto overscroll-contain px-1 pb-4">
	{#if tab.setup}
		<section class="mb-4 text-[13px]" aria-label={tab.setup.title} data-testid="check-commands">
			<h2 class="m-0 mb-1 text-[13px] font-semibold">{tab.setup.title}</h2>
			{#each tab.setup.lines as line (line)}<p class="m-0 mb-1 text-muted-foreground">{line}</p>{/each}
			{#if tab.commands.length}
				<ol class="m-0 my-2 list-none p-0" aria-label="Saved commands">
					{#each tab.commands as c, i (c.name)}
						<li class="border-b py-1.5 last:border-b-0">
							{#if tab.form?.of === c.name}{@render form(`Edit ${c.name}`)}
							{:else}
								<div class="flex flex-wrap items-center gap-2">
									<span class="font-medium [overflow-wrap:anywhere]">{c.name}</span>
									<code class="min-w-0 flex-1 font-code text-xs text-muted-foreground [overflow-wrap:anywhere]">{c.command}</code>
									<button type="button" class={btn('ghost')} aria-label="Move {c.name} up" disabled={acting || i === 0} onclick={press(() => tab.move(i, -1))}>Move up</button>
									<button type="button" class={btn('ghost')} aria-label="Move {c.name} down" disabled={acting || i === tab.commands.length - 1} onclick={press(() => tab.move(i, 1))}>Move down</button>
									<button type="button" class={btn('ghost')} aria-label="Edit {c.name}" disabled={acting} onclick={() => tab.openForm(c)}>Edit</button>
									<button type="button" class={btn('ghost')} aria-label="Remove {c.name}" disabled={acting} onclick={press(() => tab.remove(c))}>Remove</button>
								</div>
							{/if}
						</li>
					{/each}
				</ol>
			{/if}
			{#if tab.adding}{@render form('Add a command')}
			{:else if !tab.form}
				{#if tab.refused}<p class="m-0 mb-2 text-[var(--ds-danger)]" role="alert">{tab.refused}</p>{/if}
				<button type="button" class="{btn()} mt-1" disabled={acting} onclick={() => tab.openForm()}>Add command</button>
			{/if}
		</section>
	{/if}
	{#if error}
		<p class="m-5 text-[13px] text-[var(--ds-danger)]" role="alert">
			{error} <button type="button" class="underline underline-offset-3" onclick={retry}>Retry</button>
		</p>
	{:else if !checks}
		<p class="m-5 text-[13px] text-muted-foreground" role="status">Loading checks…</p>
	{:else if !checks.checks.length && !checks.superseded.length}
		{#if checks.warning}<p class="mx-5 mt-3 text-[13px] text-muted-foreground" role="status">{checks.warning}</p>{/if}
		{#if tab.none}<p class="m-5 text-[13px] text-muted-foreground">{tab.none}</p>{/if}
	{:else}
		{#if checks.warning}<p class="mx-5 mt-3 text-[13px] text-muted-foreground" role="status">{checks.warning}</p>{/if}
			{#if checks.summary}<p class="m-0 mb-2 text-[length:var(--type-caption)] text-muted-foreground">{checks.summary}</p>{/if}
			<!-- Failing jobs first, then running ones (the server's order). -->
			<ul class="m-0 flex list-none flex-col gap-2 p-0" aria-label="Checks" data-testid="checks-list">
				{#each listed as c (c.id)}{@render card(c)}{/each}
			</ul>
			{#if checks.superseded.length}
				<button type="button" class="mt-3 rounded-md px-2 py-1.5 text-[13px] text-muted-foreground hover:bg-accent" aria-expanded={tab.supersededOpen} onclick={() => (tab.supersededOpen = !tab.supersededOpen)}
					>Superseded runs ({checks.superseded.length}) {tab.supersededOpen ? '▴' : '▾'}</button
				>
				{#if tab.supersededOpen}
					<ul class="m-0 mt-2 flex list-none flex-col gap-2 p-0">{#each checks.superseded as c (c.id)}{@render card(c)}{/each}</ul>
				{/if}
			{/if}
	{/if}
	</div>
</div>
