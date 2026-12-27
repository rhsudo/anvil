<script lang="ts">
	// The donor's PR page (components/PrSummary.tsx) with its Summary (PrFeedbackView.tsx), Changes
	// (PrChangesView.tsx), Commits (PrCommitsView.tsx) and Checks (PrChecksView.tsx) tabs; a PR opens on Summary, as the
	// donor's. Opening the page marks the PR read. A Forgejo PR's route and a Local PR's (`/local/pr`) both show it; a
	// Local PR's Checks are its repository's own workflows, run by Anvil, and it has no tab in the strip.
	import Title from '#lib/Title.svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import SummaryTab from '#lib/SummaryTab.svelte';
	import PrSidebar from '#lib/PrSidebar.svelte';
	import CommitsTab from '#lib/CommitsTab.svelte';
	import ChecksTab from '#lib/ChecksTab.svelte';
	import GuideTab from '#lib/GuideTab.svelte';
	import ReviewTab from '#lib/ReviewTab.svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { PRHeader, PRTabs, banner, bannerTone, btn } from '@anvil/design-system';
	import ChangesTab from '#lib/ChangesTab.svelte';
	import { comments, loadThreads } from '#lib/comments.svelte.ts';
	import { store, watchQueue } from '#lib/queue.svelte.ts';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';
	import { resetReview, type Place, type PrRef } from '#lib/review.svelte.ts';
	import { untrack } from 'svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import type { GetPrResponse } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		href
	}: {
		/** The same object while the PR is the same: a new one loads it again. */
		prRef: PrRef;
		/** The page's address up to its tab's query: `/pr/o/r/1?` or `/local/pr?path=…&n=1&`. */
		href: string;
	} = $props();
	const local = $derived(!!prRef.local);
	let detail = $state<GetPrResponse>();
	let error = $state('');
	/** The read has gone unanswered for 2 s: the page says what it waits for. */
	let slow = $state(false);
	/** Retry: counts up, and the PR loads again. */
	let tries = $state(0);
	/** The PR's moves are matched (`GetMoves` answered): each file asks again for its notes. */
	let moved = $state(false);
	/** The Commits tab's count, once it has listed them. */
	let commitCount = $state(0);
	/** The Checks tab's count ("5/6"): read with the PR, then live while the tab is open. */
	let checksTally = $state('');
	/** The Changes tab, for jumps from Summary's threads. */
	let changes = $state<{ jump: (path: string, row?: Place) => Promise<void>; reset: () => void }>();

	$effect(() => {
		const ref = prRef;
		void tries;
		let current = true;
		detail = undefined;
		error = '';
		slow = false;
		const wait = setTimeout(() => (slow = true), 2_000);
		moved = false;
		checksTally = '';
		resetReview();
		// Untracked: it reads and writes the comments store, which would run this effect again.
		untrack(() => void loadThreads(ref));
		untrack(() => changes?.reset());
		pr.getPr({ pr: ref })
			.then((r) => {
				if (!current) return;
				detail = r;
				// Matching reads the PR's files on the server; the diffs show meanwhile, and the notes come after.
				pr.getMoves({ pr: ref })
					.then((m) => current && (moved = m.paths.length > 0))
					.catch(() => {});
			})
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		// The tab's count only: a PR whose checks cannot be read shows none, and the tab says why.
		pr.getChecks({ pr: ref })
			.then((c) => current && (checksTally = c.tally))
			.catch(() => {});
		return () => {
			current = false;
			clearTimeout(wait);
		};
	});

	// Forgejo is slow or refused: what the queue already has of the PR, from Anvil's own memory.
	const late = $derived(!local && !detail && (slow || !!error));
	$effect(() => {
		if (!late) return;
		const abort = new AbortController();
		void watchQueue(abort.signal);
		return () => abort.abort();
	});
	const queued = $derived(
		late ? store.snapshot?.rows.find((r) => r.member?.repo === `${prRef.owner}/${prRef.repo}` && r.member.number === prRef.index)?.member : undefined
	);

	/** After an action: the PR again (state, title, update time), keeping what the page shows. */
	function reload() {
		const ref = prRef;
		pr.getPr({ pr: ref })
			.then((r) => ref === prRef && (detail = r))
			.catch(() => {});
	}

	// A Local PR's gates read the reader's own reviews: re-read it (and so its sidebar) when its threads change, as a
	// posted review does. A Forgejo PR's approvals are other people's, and arrive with the queue.
	$effect(() => {
		if (!local || !comments.data) return;
		untrack(reload);
	});

	/** The tab, in the URL (`?tab=changes`) so a reload or a link keeps it. Changes stays mounted while hidden, so its
	 * diffs and scroll survive a switch, as the donor keeps visited tabs. */
	const tab = $derived.by(() => {
		const t = page.url.searchParams.get('tab');
		return t === 'changes' || t === 'commits' || t === 'checks' || (assistant() && (t === 'guide' || t === 'review')) ? t : 'summary';
	});
	/** The open commit (`?commit=`), so a reload or a link keeps it; empty: the newest. */
	const commit = $derived(page.url.searchParams.get('commit') ?? '');
	/** The open check (`?job=`), as `job:<id>` or `status:<id>`; empty: the first listed. */
	const job = $derived(page.url.searchParams.get('job') ?? '');
	/** The tab's link; `at` is its open commit (Commits) or check (Checks). */
	const tabHref = (t: string, at = '') => `${href}tab=${t}${at ? `&${t === 'checks' ? 'job' : 'commit'}=${encodeURIComponent(at)}` : ''}`;
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route resolves `href`; only the query differs
	const show = (t: string, at = '') => goto(tabHref(t, at), { reset: false });

	const p = $derived(detail?.pr);
	const inspector = $derived(tab === 'summary');
	const files = $derived(detail?.files ?? []);
	const prState = $derived(p?.merged ? 'merged' : p?.state === 'closed' ? 'closed' : p?.isDraft ? 'draft' : 'open');
	/** A finding from the Review tab: Changes, at its lines. */
	async function findingAt(path: string, start: number, end: number) {
		await show('changes');
		await changes?.jump(path, { side: 'after', line: start, end });
	}
	/** A thread from Summary or the outdated list: Changes, at its line; one whose line left the diff, in that list. */
	async function openThread(t: ReviewThread) {
		await show('changes');
		if (t.outdated) comments.showOutdated = true;
		else await changes?.jump(t.path, { side: t.side, line: t.line, end: t.line });
	}

	// What the Guide and Review tabs show beside their names: a dot while writing or written, the findings' count.
	let guideMark = $state<{ dot?: 'ready' | 'running' }>({});
	let reviewMark = $state<{ dot?: 'running'; count?: number }>({});
</script>

<Title page={p ? `${p.title} · #${p.number}` : 'Pull request'} />

{#if !p}
	<div class="flex flex-col items-start gap-3 px-6 pt-4">
		{#if queued}<h1 class="m-0 text-[20px] font-semibold">{queued.title} <span class="font-normal text-muted-foreground">#{queued.number}</span></h1>{/if}
		{#if error}
			<p class="self-stretch rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-3 py-2 text-[var(--ds-danger)]" role="alert">{error}</p>
		{:else}
			<p class="text-muted-foreground" role="status">{late ? 'Waiting for Forgejo to answer…' : 'Loading pull request…'}</p>
		{/if}
		{#if error || slow}<button type="button" class={btn()} onclick={() => tries++}>Retry</button>{/if}
	</div>
{:else}
	<div class="flex h-full min-h-0 flex-col">
		<PRHeader
			pr={{ number: p.number, title: p.title, repo: p.repo, author: p.author, state: prState, add: p.additions, del: p.deletions, files: files.length }}
			url={p.url}
		>
			{#snippet meta()}
				{#if detail?.updated}<span class="whitespace-nowrap" title={new Date(p.updatedAt).toLocaleString()}>{detail.updated}</span>{/if}
			{/snippet}
		</PRHeader>
		{#if detail?.baseCi}
			{@const ci = detail.baseCi}
			<p class="{banner} {bannerTone[ci.state === 'failure' ? 'danger' : 'warn']}" data-testid="base-ci" role="status">
				{#if ci.state === 'failure'}
					{ci.branch}'s CI is failing {ci.headIsMerge ? 'since this merged' : 'after later commits'}{#if ci.failingUrl}
						·
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo, not an app route -->
						<a href={ci.failingUrl} target="_blank" rel="noreferrer" class="underline underline-offset-3">Open the failing job ↗</a>{/if}
				{:else}
					{ci.branch}'s CI is running…
				{/if}
			</p>
		{/if}
		{#if detail?.diffWarning}
			<p class="{banner} {bannerTone.warn}" role="status">{detail.diffWarning}</p>
		{/if}
		<!-- A tab switch keeps the scroll and the focus (SvelteKit's `reset`, read from ancestors). -->
		<div data-sveltekit-reset="false">
			<PRTabs
				label="Pull request"
				value={tab}
				items={[
					{ id: 'summary', label: 'Summary', href: tabHref('summary') },
					{ id: 'changes', label: 'Changes', count: files.length, href: tabHref('changes') },
					{ id: 'commits', label: 'Commits', count: commitCount || '', href: tabHref('commits', commit) },
					{ id: 'checks', label: 'Checks', count: checksTally, href: tabHref('checks', job) },
					// Quiet mode: no AI tab; what they wrote stays on the server and shows again in Assistant mode.
					...(assistant()
						? [
								{ id: 'guide', label: 'Guide', href: tabHref('guide'), ...guideMark },
								{ id: 'review', label: 'Review', href: tabHref('review'), ...reviewMark }
							]
						: [])
				]}
			/>
		</div>

		<!-- The inspector (readiness, merge, reviewers) sits beside Summary only: Changes needs the width for the diff.
		     On the other tabs it stays mounted, hidden, so it keeps following the checks. Changes fills its column with
		     its own panes; the other tabs keep their margin. -->
		<div class="grid min-h-0 flex-1 {inspector ? 'grid-cols-[minmax(0,1fr)_var(--ds-inspector-w)]' : 'grid-cols-1'}">
			<div class="flex min-h-0 min-w-0 flex-col">
				<div class={tab === 'summary' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<SummaryTab {prRef} updatedAt={p.updatedAt} onchanges={() => show('changes')} onthread={openThread} />
				</div>

				<div class={tab === 'commits' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<CommitsTab {prRef} bind:count={commitCount} updatedAt={p.updatedAt} selected={commit} open={tab === 'commits'} onselect={(sha: string) => show('commits', sha)} />
				</div>

				<div class={tab === 'checks' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<ChecksTab {prRef} bind:tally={checksTally} updatedAt={p.updatedAt} selected={job} open={tab === 'checks'} onselect={(id: string) => show('checks', id)} />
				</div>

				{#if assistant()}
					<div class={tab === 'guide' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
						<GuideTab bind:mark={guideMark} {prRef} {files} />
					</div>
					<div class={tab === 'review' ? 'flex min-h-0 flex-1 flex-col px-3 pt-3' : 'hidden'}>
						<ReviewTab bind:mark={reviewMark} {prRef} open={tab === 'review'} onjump={findingAt} />
					</div>
				{/if}

				<div class={tab === 'changes' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
					<ChangesTab bind:this={changes} {prRef} {files} additions={p.additions} deletions={p.deletions} {moved} active={tab === 'changes'} onthread={openThread} />
				</div>
			</div>
			<div class={inspector ? 'grid min-h-0' : 'hidden'}>
				<PrSidebar {prRef} headSha={p.headSha} updatedAt={p.updatedAt} onchanged={reload} />
			</div>
		</div>
	</div>
{/if}
