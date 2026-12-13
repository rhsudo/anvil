<script lang="ts">
	// The donor's Commits tab (components/PrCommitsView.tsx), one commit at a time against its first parent: the list
	// (newest first, an unread dot until every file is viewed), the commit's message and baseline, then its files
	// through the Changes diff with `commit` set. Ranges, the parent picker, stacks, prefetch and Ask are not ported.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import { markJump } from '#lib/here.ts';
	import { startRequest } from '#lib/optimistic.ts';
	import { btn } from '@anvil/design-system';
	import type { GetCommitResponse, PrCommit } from '../client/anvil/v1/pr_pb.ts';
	import type { Stats as StatsData } from '../client/anvil/v1/issue_pb.ts';
	import Stats from '#lib/Stats.svelte';
	import type { Place, PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		updatedAt,
		selected,
		open,
		onselect,
		count = $bindable(0)
	}: {
		prRef: PrRef;
		/** The PR's update time: a push lists the commits again; the open commit stays. */
		updatedAt: string;
		/** The commit in the URL (`?commit=`); empty: the newest. */
		selected: string;
		/** The tab is showing. The commit loads before, so it opens whole; its diffs wait for the first open, so their
		 * file reads don't queue ahead of the Changes tab's. */
		open: boolean;
		onselect: (sha: string) => void;
		/** How many commits the PR has, for the tab's label. */
		count?: number;
	} = $props();

	let commits = $state<PrCommit[]>();
	/** Local changes' branch stats (working, then idle since the last commit); unset for a PR. */
	let stats = $state<StatsData>();
	let listError = $state('');
	$effect(() => {
		const ref = prRef;
		void updatedAt;
		let current = true;
		listError = '';
		pr.getCommits({ pr: ref })
			.then((r) => {
				if (!current) return;
				commits = r.commits;
				stats = r.stats;
				count = r.commits.length;
			})
			.catch((e) => current && (listError = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});
	const sha = $derived(selected || commits?.[0]?.sha || '');

	let opened = $state(false);
	$effect(() => {
		if (open) opened = true;
	});

	let detail = $state<GetCommitResponse>();
	let error = $state('');
	let attempt = $state(0);
	$effect(() => {
		const [ref, at] = [prRef, sha];
		void attempt;
		if (!at) return;
		let current = true;
		detail = undefined;
		error = '';
		pr.getCommit({ pr: ref, sha: at })
			.then((r) => current && (detail = r))
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});

	/** Ticks in flight or failed, by path, over the commit's own marks (`detail.files[].viewed`). */
	let ticks = $state<Record<string, { viewed: boolean; error: string }>>({});
	$effect(() => {
		void sha;
		ticks = {};
	});
	const viewed = (path: string) => ticks[path]?.viewed ?? !!detail?.files.find((f) => f.path === path)?.viewed;
	const allViewed = $derived(!!detail?.files.length && detail.files.every((f) => viewed(f.path)));
	const unread = (c: PrCommit) => (c.sha === detail?.commit?.sha ? !allViewed : !c.viewed);

	function toggle(path: string) {
		const at = sha;
		const on = !viewed(path);
		ticks[path] = { viewed: on, error: '' };
		startRequest(
			async () => {
				const r = await pr.setViewed({ pr: prRef, paths: [path], viewed: on, commit: at });
				if (at !== sha || !detail) return;
				for (const s of r.files) {
					const f = detail.files.find((f) => f.path === s.path);
					if (f) f.viewed = s.viewed;
				}
				const c = commits?.find((c) => c.sha === at);
				if (c) c.viewed = detail.files.every((f) => f.viewed);
			},
			(state, e) => {
				if (state === 'failed' && at === sha) ticks[path] = { viewed: !on, error: e };
			},
			() => {
				if (at === sha && !ticks[path]?.error) delete ticks[path];
			}
		);
	}

	const anchor = (path: string) => `commit-file-${encodeURIComponent(path)}`;
	function jump(path: string, row?: Place) {
		const section = document.getElementById(anchor(path));
		if (!section) return;
		if (row && row.side === 'after' && markJump(section, row.line, Math.max(row.line, row.end))) return;
		section.scrollIntoView({ block: 'start' });
	}

	const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
	function ago(at: string): string {
		const seconds = (Date.parse(at) - Date.now()) / 1000;
		const steps: [Intl.RelativeTimeFormatUnit, number][] = [
			['year', 31536000],
			['month', 2592000],
			['week', 604800],
			['day', 86400],
			['hour', 3600],
			['minute', 60]
		];
		for (const [unit, size] of steps) if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
		return 'just now';
	}
	const short = (s: string) => s.slice(0, 7);
	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
</script>

<div class="grid min-h-0 flex-1 grid-cols-[16rem_minmax(0,1fr)] gap-4">
	<aside class="min-h-0 overflow-y-auto border-r [scrollbar-gutter:stable]" aria-label="Commits">
		{#if stats?.timeline.length}
			<div class="border-b border-border"><Stats {stats} tones={{ working: 'info', idle: 'muted' }} words={{ working: 'Working', idle: 'Since last commit' }} /></div>
		{/if}
		{#if listError}
			<p role="alert" class="p-3 text-[length:var(--type-caption)] text-[var(--ds-danger)]">{listError}</p>
		{:else if !commits}
			<p role="status" class="p-3 {caption}">Loading commits…</p>
		{:else if !commits.length}
			<p class="p-3 {caption}">No commits in this PR.</p>
		{:else}
			{#each commits as c (c.sha)}
				{@const dot = unread(c)}
				<button
					type="button"
					class="block w-full border-b px-3 py-2 text-left hover:bg-accent aria-pressed:bg-accent aria-pressed:shadow-[inset_1px_0_var(--primary)]"
					aria-pressed={c.sha === sha}
					data-testid="commit-row"
					onclick={() => onselect(c.sha)}
				>
					<span class="flex items-start gap-2">
						<span class="flex h-[1.5em] w-2 flex-none items-center" aria-hidden="true">
							{#if dot}<span class="size-2 rounded-full bg-primary" data-testid="commit-unread"></span>{/if}
						</span>
						<span class="sr-only">{dot ? 'Unviewed: ' : 'Viewed: '}</span>
						<span
							class="line-clamp-2 min-w-0 text-[length:var(--type-control)] leading-normal [overflow-wrap:anywhere] {dot
								? 'font-semibold'
								: 'font-medium'}">{c.subject}</span
						>
					</span>
					<span class="mt-1.5 flex items-center gap-1.5 pl-4 tabular-nums {caption}">
						<span class="min-w-0 flex-1 truncate">{c.author} · {short(c.sha)}</span>
						<time class="whitespace-nowrap" datetime={c.authoredAt} title={new Date(c.authoredAt).toLocaleString()}>{ago(c.authoredAt)}</time>
					</span>
				</button>
			{/each}
		{/if}
	</aside>

	<div class="flex min-w-0 flex-col gap-4 overflow-y-auto pb-4" data-testid="commit-scroller">
		{#if error}
			<div role="alert" class="flex items-center gap-3 rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-3 py-2 text-[var(--ds-danger)]">
				<span class="flex-1">{error}</span>
				<button type="button" class={btn('ghost')} onclick={() => attempt++}>Retry</button>
			</div>
		{:else if !detail?.commit}
			{#if sha}<p role="status" class={caption}>Loading this commit…</p>{/if}
		{:else}
			{@const c = detail.commit}
			<section class="flex flex-col gap-3 border-b pb-4 text-[length:var(--type-caption)] select-text" aria-label="Commit">
				<h2 class="max-w-[var(--measure-prose)] text-[length:var(--type-panel-title)] leading-snug font-semibold [overflow-wrap:anywhere]">
					{c.subject}
				</h2>
				<div class="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-muted-foreground">
					<span class="text-foreground">{c.author}</span>
					<code>{short(c.sha)}</code>
					<time datetime={c.authoredAt} title={new Date(c.authoredAt).toLocaleString()}>{ago(c.authoredAt)}</time>
				</div>
				{#if c.body}
					<p class="max-w-[var(--measure-prose)] text-[length:var(--type-body)] leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">{c.body}</p>
				{/if}
				<p class="text-muted-foreground" data-testid="commit-baseline">
					{#if detail.parent}Parent <code>{short(detail.parent)}</code> → <code>{short(c.sha)}</code>{:else}Initial commit{/if}
				</p>
				<details class="text-muted-foreground">
					<summary class="w-fit cursor-pointer">Commit metadata</summary>
					<p class="mt-2 leading-relaxed [overflow-wrap:anywhere]">
						Commit <code>{c.sha}</code><br />
						Authored by {c.author}, {new Date(c.authoredAt).toLocaleString()}<br />
						Committed by {c.committer}, {new Date(c.committedAt).toLocaleString()}<br />
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the commit on Forgejo, not an app route -->
						<a href={c.url} target="_blank" rel="noreferrer" class="hover:text-foreground hover:underline">Open in Forgejo ↗</a>
					</p>
					<p class="mt-2">Viewed progress is for this commit and does not affect the full pull request.</p>
				</details>
			</section>
			{#if !detail.files.length}
				<p class={caption}>This commit has no file changes.</p>
			{:else}
				{#if allViewed}<p role="status" class={caption} data-testid="commit-all-viewed">All files viewed</p>{/if}
				{#each Object.entries(ticks).filter(([, t]) => t.error) as [path, t] (path)}
					<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Viewed not saved: {t.error}</p>
				{/each}
				{#each detail.files as f (f.path)}
					<section id={anchor(f.path)} class="scroll-mt-4 overflow-clip rounded-md border border-black/40" aria-label={f.path}>
						<DiffFileHeader {prRef} file={f} commit={{ viewed: viewed(f.path), toggle: () => toggle(f.path) }} />
						{#if opened && !viewed(f.path)}
							<ChangesDiff {prRef} file={f} commit={c.sha} onjump={jump} />
						{/if}
					</section>
				{/each}
			{/if}
		{/if}
	</div>
</div>
