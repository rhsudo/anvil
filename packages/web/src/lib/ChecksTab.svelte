<script lang="ts">
	import { tail } from './tail.ts';
	// The donor's Checks tab (components/PrChecksView.tsx List view, CheckJobSteps.tsx) on Forgejo Actions: the head's
	// jobs and commit statuses, attention first, superseded runs apart; a job's steps and its log, stored by Anvil once
	// the job completes. The Graph view, reruns, annotations and stacks are not ported (docs/parity.md).
	import { ConnectError } from '@connectrpc/connect';
	import { local, pr } from '#lib/api.ts';
	import { btn, toneText } from '@anvil/design-system';
	import { LocalRunState, type CheckStep, type GetChecksResponse, type GetJobLogResponse, type PrCheck } from '../client/anvil/v1/pr_pb.ts';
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
		/** A push lists the checks again. */
		updatedAt: string;
		/** The check in the URL (`?job=`); empty: the first listed. */
		selected: string;
		/** The tab is showing: checks and logs follow Forgejo only while it is. */
		open: boolean;
		onselect: (id: string) => void;
		/** The tab's count ("5/6"), as the server words it. */
		tally?: string;
	} = $props();

	const groupTone: Record<string, string> = { attention: toneText('danger'), running: toneText('warn'), passed: toneText('ok'), skipped: toneText('muted') };
	const groupIcon: Record<string, string> = { attention: '✕', running: '◷', passed: '✓', skipped: '–' };

	/** Reads a server stream into `onmessage` until the effect is torn down; an error lands in `onerror`. */
	function follow<T>(read: (signal: AbortSignal) => AsyncIterable<T>, onmessage: (m: T) => void, onerror: (e: string) => void) {
		const abort = new AbortController();
		void (async () => {
			try {
				for await (const m of read(abort.signal)) onmessage(m);
			} catch (e) {
				if (!abort.signal.aborted) onerror(ConnectError.from(e).rawMessage);
			}
		})();
		return () => abort.abort();
	}

	// The list, live while the tab is open: the server re-reads it every 2 s while a check runs, every 15 s otherwise.
	let checks = $state<GetChecksResponse>();
	let error = $state('');
	let retry = $state(0);
	// Run and Stop close the tab's streams while they are on their way: a browser allows six connections to Anvil, each
	// stream holds one, and a page with Guide, Review and a live log would leave Stop waiting for a free one.
	let acting = $state(false);
	$effect(() => {
		const ref = prRef;
		void updatedAt;
		void retry;
		if (!open || acting) return;
		error = '';
		return follow(
			(signal) => pr.watchChecks({ pr: ref }, { signal }),
			(r) => {
				checks = r.checks;
				tally = r.checks?.tally ?? '';
			},
			(e) => (error = e)
		);
	});

	// A Local PR's checks are Anvil's own runs (act in containers): the reader runs them again, or stops them.
	let actError = $state('');
	async function act(run: boolean) {
		const l = prRef.local;
		if (!l) return;
		acting = true;
		actError = '';
		try {
			const at = { path: l.path, number: prRef.index };
			if (run) {
				const r = await local.runLocalChecks(at);
				if (!r.ran)
					actError = `${folder ? 'These files have' : 'This head has'} no workflow files (.forgejo/workflows or .github/workflows): there is nothing to run.`;
			} else await local.stopLocalChecks(at);
			retry++;
		} catch (e) {
			actError = ConnectError.from(e).rawMessage;
		} finally {
			acting = false;
		}
	}

	// A local review (Local changes): the folder's working tree, number 0. Its run's state comes from the server.
	const folder = $derived(prRef.index === 0 && !!prRef.local);
	const runState = $derived(checks?.runState ?? LocalRunState.UNSPECIFIED);
	/** Stop while a run is queued (no job yet) or running. */
	const live = $derived(!!checks && (checks.running > 0 || runState === LocalRunState.QUEUED || runState === LocalRunState.RUNNING));
	const runLine: Partial<Record<LocalRunState, string>> = $derived({
		[LocalRunState.QUEUED]: 'Queued: it starts when the run ahead of it ends.',
		[LocalRunState.STOPPED]: 'Stopped: this run was stopped before it finished.',
		[LocalRunState.INTERRUPTED]: `Interrupted: Anvil stopped${folder ? '' : ', or the pull request closed,'} while this run was queued or running.`,
		[LocalRunState.NO_JOBS]: 'No jobs: the workflows have none for this event.'
	});

	// No filters: the server lists failing checks first, then running ones (crates/core/src/pr/checks.rs).
	const listed = $derived(checks?.checks ?? []);
	const all = $derived([...(checks?.checks ?? []), ...(checks?.superseded ?? [])]);
	const check = $derived(all.find((c) => c.id === selected) ?? (selected ? undefined : listed[0]));
	let supersededOpen = $state(false);
	/** The check's header folds its steps; it stays as set while you switch checks. */
	let stepsOpen = $state(true);
	/** The open card's sticky header: an open step's row pins just under it. */
	let headHeight = $state(0);
	$effect(() => {
		if (checks?.superseded.some((c) => c.id === selected)) supersededOpen = true;
	});

	// A running step's duration ticks each second.
	let now = $state(Date.now());
	$effect(() => {
		if (!open || check?.group !== 'running') return;
		const timer = setInterval(() => (now = Date.now()), 1000);
		return () => clearInterval(timer);
	});
	function elapsed(startedAt: string, fallback: string) {
		const start = Date.parse(startedAt);
		if (!startedAt || Number.isNaN(start)) return fallback;
		const s = Math.max(0, Math.round((now - start) / 1000));
		const [h, m] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60)];
		return h ? `${h}h ${m}m` : m ? `${m}m ${s % 60}s` : `${s}s`;
	}

	// The job's log, live: each step's text as it grows, until the job completes and Anvil stores it.
	let log = $state<GetJobLogResponse>();
	let stepLogs = $state<Record<number, string>>({});
	let logError = $state('');
	const logKey = $derived(open && !acting && check?.kind === 'actions' ? `${check.jobId}:${check.attempt}` : '');
	$effect(() => {
		const [ref, key] = [prRef, logKey];
		void retry;
		log = undefined;
		stepLogs = {};
		logError = '';
		if (!key) return;
		const [jobId, attempt] = key.split(':');
		return follow(
			(signal) => pr.watchJobLog({ pr: ref, jobId: BigInt(jobId), attempt: Number(attempt) }, { signal }),
			(r) => {
				log = r.log;
				for (const step of r.log?.steps ?? []) stepLogs[step.number] = step.text;
			},
			(e) => (logError = e)
		);
	});

	// Finished steps start closed; running and failed ones open. A click decides for that step until another check opens.
	let toggled = $state<Record<number, boolean>>({});
	const checkId = $derived(check?.id);
	$effect(() => {
		void checkId;
		toggled = {};
	});
	const expanded = (s: CheckStep) => toggled[s.number] ?? (s.group === 'running' || s.group === 'attention');

	/** Keeps a log scrolled to its end as it grows, unless the reader scrolled up (scrolling back down follows again).
	 * It watches the text itself: Svelte runs an action's `update` before the new text is in place. */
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
						>{c.group === 'running' ? elapsed(c.startedAt, c.duration) : c.duration}</span
					>
				</h2>
				<p class="mt-1 mb-0 pl-[22px] text-xs text-muted-foreground">
					{c.workflow}{#if c.runTitle} · {c.runTitle} · run #{c.runNumber}{/if} · {c.label}{#if c.attempt > 1}
						· attempt {c.attempt}{/if}
				</p>
			</button>
			{#if c.url}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the job on Forgejo, not an app route -->
				<a href={c.url} target="_blank" rel="noreferrer" class="text-xs underline underline-offset-3">Open in Forgejo ↗</a>
			{/if}
		</div>
		{#if isOpen && check}
			<div class="min-w-0 p-4 text-sm leading-relaxed" data-testid="check-detail">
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
						{logError} <button type="button" class="underline underline-offset-3" onclick={() => retry++}>Retry</button>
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
										>{(s.group === 'running' ? elapsed(s.startedAt, s.duration) : s.duration) || '—'}</span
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

<div class="flex min-h-0 min-w-0 flex-1 flex-col" data-testid="checks">
	{#if prRef.local}
		<div class="mb-3 flex flex-wrap items-center gap-3">
			{#if live}
				<button type="button" class={btn()} disabled={acting} onclick={() => act(false)}>Stop</button>
			{:else}
				<button type="button" class={btn()} disabled={acting} onclick={() => act(true)}>{checks?.stale ? 'Run again' : 'Run checks'}</button>
			{/if}
			{#if checks?.stale}<p class="m-0 text-[13px] text-muted-foreground" role="status">Ran on an earlier state of the files.</p>{/if}
			{#if runLine[runState]}<p class="m-0 text-[13px] text-muted-foreground" role="status" data-testid="run-state">{runLine[runState]}</p>{/if}
			{#if actError}<p class="m-0 text-[13px] text-[var(--ds-danger)]" role="alert">{actError}</p>{/if}
		</div>
	{/if}
	{#if error}
		<p class="m-5 text-[13px] text-[var(--ds-danger)]" role="alert">
			{error} <button type="button" class="underline underline-offset-3" onclick={() => retry++}>Retry</button>
		</p>
	{:else if !checks}
		<p class="m-5 text-[13px] text-muted-foreground" role="status">Loading checks…</p>
	{:else if !checks.checks.length && !checks.superseded.length}
		{#if checks.warning}<p class="mx-5 mt-3 text-[13px] text-muted-foreground" role="status">{checks.warning}</p>{/if}
		<p class="m-5 text-[13px] text-muted-foreground">
			{folder && !checks.headSha
				? "No checks have run on these files yet. Run checks runs the repository's workflows on the working tree."
				: folder
					? 'No checks reported for these files.'
					: 'No checks reported for this commit.'}
		</p>
	{:else}
		{#if checks.warning}<p class="mx-5 mt-3 text-[13px] text-muted-foreground" role="status">{checks.warning}</p>{/if}
		<div class="min-h-0 flex-1 overflow-auto overscroll-contain pb-4">
			{#if checks.summary}<p class="m-0 mb-2 text-[length:var(--type-caption)] text-muted-foreground">{checks.summary}</p>{/if}
			<!-- Failing jobs first, then running ones (the server's order). -->
			<ul class="m-0 flex list-none flex-col gap-2 p-0" aria-label="Checks" data-testid="checks-list">
				{#each listed as c (c.id)}{@render card(c)}{/each}
			</ul>
			{#if checks.superseded.length}
				<button type="button" class="mt-3 rounded-md px-2 py-1.5 text-[13px] text-muted-foreground hover:bg-accent" aria-expanded={supersededOpen} onclick={() => (supersededOpen = !supersededOpen)}
					>Superseded runs ({checks.superseded.length}) {supersededOpen ? '▴' : '▾'}</button
				>
				{#if supersededOpen}
					<ul class="m-0 mt-2 flex list-none flex-col gap-2 p-0">{#each checks.superseded as c (c.id)}{@render card(c)}{/each}</ul>
				{/if}
			{/if}
		</div>
	{/if}
</div>
