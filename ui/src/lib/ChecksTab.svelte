<script lang="ts">
	// The donor's Checks tab (components/PrChecksView.tsx List view, CheckJobSteps.tsx) on Forgejo Actions: the head's
	// jobs and commit statuses, attention first, superseded runs apart; a job's steps and its log, stored by Anvil once
	// the job completes. The Graph view, reruns, annotations and stacks are not ported (docs/parity.md).
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { tones } from '#lib/ui.ts';
	import type { CheckStep, GetChecksResponse, GetJobLogResponse, PrCheck } from '../client/anvil/v1/pr_pb.ts';
	import type { PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		updatedAt,
		selected,
		open,
		onselect
	}: {
		prRef: PrRef;
		/** A push lists the checks again. */
		updatedAt: string;
		/** The check in the URL (`?job=`); empty: the first listed. */
		selected: string;
		/** The tab is showing: checks and logs follow Forgejo only while it is. */
		open: boolean;
		onselect: (id: string) => void;
	} = $props();

	const groupTone: Record<string, string> = { attention: tones.danger, running: tones.warning, passed: tones.success, skipped: tones.muted };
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
	$effect(() => {
		const ref = prRef;
		void updatedAt;
		void retry;
		if (!open) return;
		error = '';
		return follow(
			(signal) => pr.watchChecks({ pr: ref }, { signal }),
			(r) => (checks = r.checks),
			(e) => (error = e)
		);
	});

	let filter = $state<'all' | 'attention' | 'running'>('all');
	const listed = $derived((checks?.checks ?? []).filter((c) => filter === 'all' || c.group === filter));
	const all = $derived([...(checks?.checks ?? []), ...(checks?.superseded ?? [])]);
	const check = $derived(all.find((c) => c.id === selected) ?? (selected ? undefined : listed[0]));
	let supersededOpen = $state(false);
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
	const logKey = $derived(open && check?.kind === 'actions' ? `${check.jobId}:${check.attempt}` : '');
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
	function tail(node: HTMLElement) {
		let pinned = true;
		const onscroll = () => (pinned = node.scrollHeight - node.scrollTop - node.clientHeight < 8);
		const follow = new MutationObserver(() => {
			if (pinned) node.scrollTop = node.scrollHeight;
		});
		node.addEventListener('scroll', onscroll);
		follow.observe(node, { childList: true, characterData: true, subtree: true });
		node.scrollTop = node.scrollHeight;
		return {
			destroy: () => {
				follow.disconnect();
				node.removeEventListener('scroll', onscroll);
			}
		};
	}

	const done = (c: PrCheck) => c.steps.filter((s) => s.group !== 'running').length;
	const filterButton = 'rounded-md px-2 py-1 text-[length:var(--type-control)] aria-pressed:bg-accent aria-pressed:font-medium hover:bg-accent';
	const pre = 'max-h-[840px] overflow-auto bg-muted p-4 font-mono text-xs leading-relaxed';
</script>

{#snippet row(c: PrCheck)}
	<button
		type="button"
		class="flex w-full items-start gap-2.5 border-b px-4 py-[11px] text-left hover:bg-accent aria-[current=true]:bg-accent aria-[current=true]:text-accent-foreground"
		aria-current={check?.id === c.id}
		data-testid="check-row"
		data-check={c.id}
		onclick={() => onselect(c.id)}
	>
		<span class="mt-0.5 w-4 shrink-0 text-center {groupTone[c.group] ?? ''}" aria-hidden="true">{groupIcon[c.group] ?? '?'}</span>
		<span class="min-w-0 flex-1">
			<strong class="block text-[13px] leading-normal font-semibold [overflow-wrap:anywhere]">{c.name}</strong>
			<small class="mt-[3px] block text-xs text-muted-foreground">{c.workflow} · {c.label}</small>
		</span>
		<span class="text-xs whitespace-nowrap text-muted-foreground tabular-nums">{c.duration}</span>
	</button>
{/snippet}

<div class="flex min-h-0 min-w-0 flex-1 flex-col rounded-lg border" data-testid="checks">
	<div class="flex items-center justify-between gap-3 border-b px-5 py-2.5">
		<div role="group" aria-label="Filter checks" class="flex flex-wrap gap-1">
			<button type="button" class={filterButton} aria-pressed={filter === 'all'} onclick={() => (filter = 'all')}>All checks</button>
			<button type="button" class={filterButton} aria-pressed={filter === 'attention'} onclick={() => (filter = 'attention')}
				>Needs attention ({checks?.attention ?? 0})</button
			>
			<button type="button" class={filterButton} aria-pressed={filter === 'running'} onclick={() => (filter = 'running')}
				>Running ({checks?.running ?? 0})</button
			>
		</div>
		<div class="flex items-center gap-3 text-[length:var(--type-caption)] text-muted-foreground">
			{#if checks?.summary}<span>{checks.summary}</span>{/if}
		</div>
	</div>

	{#if error}
		<p class="m-5 text-[13px] text-destructive" role="alert">
			{error} <button type="button" class="underline underline-offset-3" onclick={() => retry++}>Retry</button>
		</p>
	{:else if !checks}
		<p class="m-5 text-[13px] text-muted-foreground" role="status">Loading checks…</p>
	{:else if !checks.checks.length && !checks.superseded.length}
		<p class="m-5 text-[13px] text-muted-foreground">No checks reported for this commit.</p>
	{:else}
		{#if checks.warning}<p class="mx-5 mt-3 text-[13px] text-muted-foreground" role="status">{checks.warning}</p>{/if}
		<div class="grid min-h-0 flex-1 grid-cols-[minmax(240px,30%)_minmax(0,1fr)]">
			<div class="overflow-auto overscroll-contain border-r pb-6" data-testid="checks-list">
				{#each listed as c (c.id)}{@render row(c)}{:else}
					<p class="my-2 px-4 text-[13px] text-muted-foreground">No checks match this filter.</p>
				{/each}
				{#if checks.superseded.length}
					<details class="mt-3" bind:open={supersededOpen}>
						<summary class="cursor-pointer px-4 py-2 text-[13px] text-muted-foreground">Superseded runs ({checks.superseded.length})</summary>
						{#each checks.superseded as c (c.id)}{@render row(c)}{/each}
					</details>
				{/if}
			</div>

			<div class="min-w-0 overflow-auto overscroll-contain p-6 text-sm leading-relaxed" data-testid="check-detail">
				{#if !check}
					<p class="text-muted-foreground">Select a check</p>
				{:else}
					<div class="mb-6 flex flex-wrap items-start justify-between gap-3 border-b pb-4">
						<div class="min-w-0 flex-1">
							<h2 class="flex items-center gap-2 text-lg font-semibold [overflow-wrap:anywhere]">
								<span class={groupTone[check.group] ?? ''} aria-hidden="true">{groupIcon[check.group] ?? '?'}</span>{check.name}
							</h2>
							<p class="mt-1 text-xs text-muted-foreground">
								{#if check.runTitle}{check.runTitle} · run #{check.runNumber} ·
								{/if}{check.label}{#if check.attempt > 1}
									· attempt {check.attempt}{/if}{#if check.duration}
									· {check.group === 'running' ? elapsed(check.startedAt, check.duration) : check.duration}{/if}
							</p>
						</div>
						{#if check.url}
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the job on Forgejo, not an app route -->
							<a href={check.url} target="_blank" rel="noreferrer" class="text-xs underline underline-offset-3">Open in Forgejo ↗</a>
						{/if}
					</div>

					{#if check.kind === 'status'}
						<p>{check.description || 'No description reported.'}</p>
					{:else}
						<section aria-label="Job steps" data-testid="check-log" data-stored={log?.stored ?? false}>
							<h3 class="mb-2 flex flex-wrap items-baseline gap-x-3 font-semibold">
								Job steps
								{#if check.steps.length}<span class="text-xs font-normal text-muted-foreground">{done(check)} of {check.steps.length} complete</span>{/if}
							</h3>
							{#if logError}
								<p class="my-2 text-[13px] text-destructive" role="alert">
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
										<li class="border-b" data-state={s.group}>
											<button
												type="button"
												class="grid w-full grid-cols-[16px_minmax(0,1fr)_auto_minmax(88px,auto)] items-center gap-2.5 px-3 py-2.5 text-left text-[13px] hover:bg-accent {s.group ===
												'running'
													? 'rounded-sm bg-accent'
													: ''}"
												aria-expanded={open}
												onclick={() => (toggled[s.number] = !open)}
											>
												<span class="text-center {groupTone[s.group] ?? ''}" aria-hidden="true">{groupIcon[s.group] ?? '?'}</span>
												<span class="[overflow-wrap:anywhere] {s.group === 'running' ? 'font-semibold' : ''}">{s.name}</span>
												<span class="text-xs {s.group === 'attention' ? tones.danger : 'text-muted-foreground'}">{s.label}</span>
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
				{/if}
			</div>
		</div>
	{/if}
</div>
