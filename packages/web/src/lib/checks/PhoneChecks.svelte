<!--
	Checks on a phone: what failed with the end of its log, then every check; one check with its steps; or one step's log, on a
	screen of its own. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { untrack } from 'svelte';
	import { PhoneRow, PhoneTextField, phone, press, toneText, type Tone } from '@anvil/design-system';
	import { noun } from '#lib/comments.svelte.ts';
	import type { Tabbed } from '#lib/pr/tabs.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { tail } from '#lib/tail.ts';
	import type { PrCheck } from '../../client/anvil/v1/pr_pb.ts';
	import { Checks, about } from './state.svelte.ts';

	let { view }: { view: Tabbed } = $props();

	const tab = new Checks(() => ({
		prRef: view.prRef,
		updatedAt: view.updatedAt,
		selected: view.job,
		open: true,
		paged: true,
		ontally: (t) => (view.checksTally = t)
	}));
	const { now: checks, listed, check, failure, failed, log, stepLogs } = $derived(tab);

	const tones: Record<string, Tone> = { attention: 'danger', running: 'warn', passed: 'ok', skipped: 'muted' };
	const list = $derived(view.tabHref('checks'));
	const at = (c: PrCheck, step: number | 'log') => `${view.tabHref('checks', c.id)}&step=${step}`;
	/** The step whose log says why the open check failed; none when its log isn't split. */
	const broken = $derived(check?.steps.find((s) => s.group === 'attention'));
	const text = (step: string) => (step === 'log' ? log?.text : stepLogs[Number(step)]) ?? '';
	const waits = $derived(tab.logError ? '' : log ? 'No output.' : 'Loading log…');
	/** The end of a log: where a failure says why. */
	const LINES = 15;
	const end = (t: string) => t.trimEnd().split('\n').slice(-LINES).join('\n');

	/** How far the list was scrolled when a check opened. */
	let place = 0;
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = place));
	const quiet = 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]';
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const code = 'font-code text-[13px] leading-[1.5] whitespace-pre-wrap [overflow-wrap:anywhere] select-text';
</script>

<!-- Running a failed check again, or why it can't, and the agent that fixes it. -->
{#snippet again(c: PrCheck)}
	{#if c.canRerun}<button type="button" class={phone.btn()} disabled={tab.acting} onclick={press(() => tab.again(c))}>Run again</button>{/if}
	{#if failed?.id === c.id}<p role="alert" class={alert}>{failed?.why}</p>
	{:else if c.group === 'attention' && c.noRerun}<p class={quiet} data-testid="no-rerun">{c.noRerun}</p>{/if}
	{#if tab.agents && c.canAskFix}<button type="button" class={phone.btn()} disabled={tab.acting} onclick={press(() => tab.askFix(c))}>Ask an agent to fix it</button>{/if}
	{#if tab.agents && c.fixSession}
		<a href="{resolve('/local/terminal')}?id={encodeURIComponent(c.fixSession)}" class={phone.btn()}>Open the agent's session</a>
		{#if c.fixNote}<p role="status" class={quiet}>{c.fixNote}</p>{/if}
	{/if}
{/snippet}

{#snippet logTrouble()}
	{#if tab.logError}
		<p role="alert" class={alert}>{tab.logError}</p>
		<button type="button" class={phone.btn()} onclick={tab.retry}>Retry</button>
	{:else if log?.refused}<p role="status" class={quiet}>{log.refused}</p>{/if}
{/snippet}

{#snippet rows(of: PrCheck[])}
	{#each of as c (c.id)}
		<PhoneRow href={view.tabHref('checks', c.id)} title={c.name} dot={tones[c.group]} sub={[about(c), tab.took(c)].filter(Boolean).join(' · ')} />
	{/each}
{/snippet}

<!-- A command, added or edited; an edited one is also moved and removed here. -->
{#snippet form(label: string, at?: number)}
	{#if tab.form}
		<form class="border-b border-border bg-card" aria-label={label} onsubmit={press(tab.saveForm)} {@attach (el: HTMLFormElement) => el.querySelector('input')?.focus()}>
			<PhoneTextField label="Name" placeholder="Tests" autocomplete="off" bind:value={tab.form.name} />
			<PhoneTextField label="Command line" placeholder="just test" autocomplete="off" literal bind:value={tab.form.command} />
			<div class="flex flex-col gap-2 p-4">
				{#if tab.refused}<p role="alert" class={alert}>{tab.refused}</p>{/if}
				<button type="submit" class={phone.btn('primary')} disabled={tab.acting}>Save</button>
				<button type="button" class={phone.btn()} disabled={tab.acting} onclick={tab.closeForm}>Cancel</button>
				{#if at !== undefined}
					<button type="button" class={phone.btn()} disabled={tab.acting || at === 0} onclick={press(() => tab.move(at, -1))}>Move up</button>
					<button type="button" class={phone.btn()} disabled={tab.acting || at === tab.commands.length - 1} onclick={press(() => tab.move(at, 1))}>Move down</button>
					<button type="button" class={phone.btn('danger')} disabled={tab.acting} onclick={press(() => tab.remove(tab.commands[at]))}>Remove</button>
				{/if}
			</div>
		</form>
	{/if}
{/snippet}

{#if view.job && !check}
	<TopBar sub="Check" back={list} />
	<div class="flex flex-col gap-3 p-4 font-sans text-[15px]">
		{#if tab.error}
			<p role="alert" class={alert}>{tab.error}</p>
			<button type="button" class={phone.btn()} onclick={tab.retry}>Retry</button>
		{:else}
			<p role="status" class="text-muted-foreground">{checks ? `This check is no longer listed: the ${noun()} has newer ones.` : 'Loading this check…'}</p>
		{/if}
	</div>
{:else if check && view.step}
	{@const step = check.steps.find((s) => String(s.number) === view.step)}
	<TopBar sub="{check.name} · {step ? [step.name, step.label, tab.took(step)].filter(Boolean).join(' · ') : 'Log'}" back={view.tabHref('checks', check.id)} />
	{#if tab.logError || log?.refused}<div class="flex flex-col gap-3 p-4 font-sans">{@render logTrouble()}</div>
	{:else}
		<!-- It follows its end while the step runs, until the reader scrolls up (tail.ts). -->
		{#key view.step}<pre class="min-h-0 flex-1 overflow-y-auto p-4 pb-[max(env(safe-area-inset-bottom),16px)] {code}" data-testid="step-log" use:tail>{text(view.step) || waits}</pre>{/key}
	{/if}
{:else if check && view.job}
	<TopBar sub="Check · {check.label}" back={list} />
	<div class="min-h-0 flex-1 overflow-y-auto pb-6 font-sans text-[15px] leading-[1.5]" data-testid="check-detail" data-state={check.group}>
		<div class="flex flex-col gap-3 border-b border-border p-4">
			<h2 class="text-[19px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{check.name}</h2>
			<p class={quiet}>{[about(check), tab.took(check)].filter(Boolean).join(' · ')}</p>
			{#if check.kind === 'status'}<p class="[overflow-wrap:anywhere]">{check.description || 'No description reported.'}</p>{/if}
			{@render again(check)}
			{#if check.url}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the job on Forgejo, not an app route -->
				<a href={check.url} target="_blank" rel="noreferrer" class={phone.btn()}>Open in Forgejo ↗</a>
			{/if}
			{@render logTrouble()}
		</div>
		{#if check.kind === 'actions'}
			{#each check.steps as s (s.number)}
				<PhoneRow href={at(check, s.number)} title={s.name} dot={tones[s.group]} sub={[s.label, tab.took(s)].filter(Boolean).join(' · ')} />
			{:else}
				<p class="p-4 {quiet}">{check.group === 'running' ? 'Waiting for job steps.' : 'No job steps were reported.'}</p>
			{/each}
			{#if log?.text}<PhoneRow href={at(check, 'log')} title="Whole log" sub="Not split by step" />{/if}
		{/if}
	</div>
{:else}
	<div class="min-h-0 flex-1 overflow-y-auto pb-6 font-sans text-[15px] leading-[1.5]" data-testid="checks" {@attach keepPlace} onscroll={(event) => (place = event.currentTarget.scrollTop)}>
		{#if view.prRef.local}
			<div class="flex flex-col gap-2 border-b border-border p-4">
				{#if checks?.stale}<p role="status" class={quiet}>Ran on an earlier state of the files.</p>{/if}
				{#if tab.runLine}<p role="status" class={quiet} data-testid="run-state">{tab.runLine}</p>{/if}
				{#if failed && !failed.id}<p role="alert" class={alert}>{failed.why}</p>{/if}
				{#if tab.live}<button type="button" class={phone.btn()} disabled={tab.acting} onclick={press(tab.stop)}>Stop</button>
				{:else}<button type="button" class={phone.btn()} disabled={tab.acting} onclick={press(tab.run)}>{checks?.stale ? 'Run again' : 'Run checks'}</button>{/if}
			</div>
		{/if}
		{#if tab.setup}
			<section aria-label={tab.setup.title} data-testid="check-commands">
				<div class="flex flex-col gap-1 border-b border-border p-4">
					<h2 class="font-[650]">{tab.setup.title}</h2>
					{#each tab.setup.lines as line (line)}<p class={quiet}>{line}</p>{/each}
				</div>
				{#each tab.commands as c, i (c.name)}
					{#if tab.form?.of === c.name}{@render form(`Edit ${c.name}`, i)}
					{:else}<PhoneRow title={c.name} sub={c.command} disabled={tab.acting} onclick={() => tab.openForm(c)} />{/if}
				{/each}
				{#if tab.adding}{@render form('Add a command')}
				{:else if !tab.form}
					<div class="flex flex-col border-b border-border p-4">
						<button type="button" class={phone.btn()} disabled={tab.acting} onclick={() => tab.openForm()}>Add command</button>
					</div>
				{/if}
			</section>
		{/if}
		{#if tab.error}
			<div class="flex flex-col gap-3 p-4">
				<p role="alert" class={alert}>{tab.error}</p>
				<button type="button" class={phone.btn()} onclick={tab.retry}>Retry</button>
			</div>
		{:else if !checks}
			<p role="status" class="p-4 text-muted-foreground">Loading checks…</p>
		{:else}
			{#if checks.warning}<p role="status" class="p-4 pb-0 {quiet}">{checks.warning}</p>{/if}
			{#if tab.none && !listed.length && !tab.superseded.length}<p class="p-4 text-muted-foreground">{tab.none}</p>{/if}
			{#if failure}
				<section class="flex flex-col gap-3 border-b border-border p-4" aria-label="What failed" data-testid="failure">
					<div>
						<h2 class="text-[17px] leading-[1.3] font-[650] [overflow-wrap:anywhere]"><span class={toneText('danger')}>{failure.label}:</span> {failure.name}</h2>
						<p class={quiet}>{broken ? `In ${broken.name}` : failure.description || failure.workflow}</p>
					</div>
					{#if failure.kind === 'actions'}
						{@render logTrouble()}
						{#if !tab.logError && !log?.refused}
							<pre class="rounded-[var(--ds-phone-radius)] bg-muted p-3 {code}" data-testid="failure-log">{end(text(broken ? String(broken.number) : 'log')) || waits}</pre>
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- `tabHref` resolved it; only the query differs -->
							<a class={phone.btn()} href={at(failure, broken?.number ?? 'log')}>{broken ? "Open this step's whole log" : 'Open the whole log'}</a>
						{/if}
					{/if}
					{@render again(failure)}
				</section>
			{/if}
			{#if listed.length}
				<div class={phone.caption}><h2 class={phone.heading}>{checks.summary}</h2></div>
				<div class="border-t border-border" data-testid="checks-list">{@render rows(listed)}</div>
			{/if}
			{#if tab.superseded.length}
				<div class="p-4">
					<button type="button" class="{phone.btn()} w-full" aria-expanded={tab.supersededOpen} onclick={() => (tab.supersededOpen = !tab.supersededOpen)}>
						{tab.supersededOpen ? 'Hide' : 'Show'} superseded runs ({tab.superseded.length})
					</button>
				</div>
				{#if tab.supersededOpen}<div class="border-t border-border" data-testid="superseded">{@render rows(tab.superseded)}</div>{/if}
			{/if}
		{/if}
	</div>
{/if}
