// The Overview's behaviour, once for both layouts. The server counts every number (OverviewService.WatchStats) and builds
// every PR lane; this only narrows the lists it holds to the chosen repository. Create it as the page starts.
import { onMount } from 'svelte';
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { ConnectError } from '@connectrpc/connect';
import type { LaneData } from '@anvil/design-system';
import { local, queue } from '#lib/api.ts';
import { board, boardCards, cardHref, followBoard, loadBoard } from '#lib/boardCards.svelte.ts';
import { forgejo, loadForgejo } from '#lib/forgejo.svelte.ts';
import { proposals } from '#lib/issues.svelte.ts';
import { review } from '#lib/local-page/words.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { inRepo, prRowInRepo } from '#lib/overview.ts';
import { overviewRow } from '#lib/overviewRows.ts';
import { failures, hidden, snooze, snoozePresets, store, watchQueue } from '#lib/queue.svelte.ts';
import { prHref } from '#lib/review-list/state.svelte.ts';
import { loadStarred, starred } from '#lib/starred.svelte.ts';
import { setRepo, stats, watchStats } from '#lib/stats.svelte.ts';
import { sessions } from '#lib/terminals.svelte.ts';
import type { LocalRepo } from '../../client/anvil/v1/local_pb.ts';
import type { OverviewLane, OverviewRow, PullRequest, SnoozePreset } from '../../client/anvil/v1/queue_pb.ts';
import { Briefing } from './briefing.svelte.ts';
import { Charts } from './charts.svelte.ts';

const row = (r: OverviewRow) => overviewRow(r, prHref(r.member));
export type Row = ReturnType<typeof row>;

const WAITING_KEY = 'anvil-overview-waiting';

export class OverviewPage {
	/** The dashboard's numbers: one stream, for the chosen repository (kept across reloads by the store). */
	readonly d = $derived(stats.latest);
	readonly filter = $derived(stats.repo);
	readonly #forge = $derived(this.d?.repositories.find((r) => r.path === this.filter)?.forge ?? '');
	readonly repoOptions = $derived([
		{ value: '', label: 'All repositories' },
		...(this.d?.repositories ?? []).map((r) => ({ value: r.path, label: r.name, title: r.path }))
	]);
	/** For "for how long" and "ago": the minute is enough. */
	nowMs = $state(Date.now());

	readonly s = $derived(store.snapshot);
	readonly briefing = new Briefing(() => this.s?.overviewBriefing, () => this.nowMs);
	readonly charts = new Charts(() => this.d);

	// Local work: the board's cards, the repositories.
	#repos = $state<LocalRepo[]>([]);
	/** Quiet mode: no goal's or agent's ask, and no Claude Code or pi session (kept, and back in Assistant mode). */
	readonly needs = $derived(assistant() ? boardCards().filter((c) => c.needs && inRepo(this.filter, c.repo)) : []);
	/** A proposal for a new issue has no goal (and so no card): it waits in its session. Under a repository, it follows its
	 * session's repository; with no session, it shows under All only. */
	readonly issueProposals = $derived(
		assistant() ? proposals.list.filter((p) => !p.goalId && inRepo(this.filter, sessions.list.find((t) => t.id === p.sessionId)?.repo ?? '')) : []
	);
	readonly needsLoaded = $derived(board.loaded);
	readonly live = $derived(sessions.list.filter((s) => s.running && (assistant() || s.kind === 'shell') && inRepo(this.filter, s.repo)));
	/** Starred repositories (Local's star). */
	readonly stars = $derived(this.#repos.filter((r) => starred.paths.includes(r.path) && inRepo(this.filter, r.path)));

	readonly o = $derived(this.s?.overview);
	/** Forgejo is set up, or not known yet. */
	readonly noForge = $derived(forgejo.setUp === false);
	/** The PR lanes are counted: before the first sync they are empty, which is not the same as all clear. */
	readonly synced = $derived(!!this.o && !!this.s?.sync?.checkedAt);
	readonly lanes: LaneData<Row>[] = $derived((this.o?.lanes ?? []).map((l) => this.#lane(l)));
	readonly action = $derived(this.lanes.filter((l) => l.id !== 'waiting'));
	readonly waiting = $derived(this.lanes.find((l) => l.id === 'waiting'));
	readonly allClear = $derived(this.action.every((l) => l.rows.length === 0));
	readonly summary = $derived(this.allClear ? undefined : this.o?.briefing || undefined);
	readonly footnote = $derived(this.o?.unchecked ? `Status not checked yet for ${this.o.unchecked} of your PRs. They join a lane when Forgejo reports it.` : undefined);
	/** Open by default, so the reader's own PRs show (the donor starts it collapsed); a collapse is kept in the browser. */
	waitingOpen = $state(localStorage.getItem(WAITING_KEY) !== 'closed');

	/** The last call that was refused. */
	error = $state('');
	/** What failed, each in words. */
	readonly errors = $derived([
		...(store.streamError ? [{ id: 'stream', text: `Updates stopped: ${store.streamError}. Retrying…` }] : []),
		...(this.error ? [{ id: 'call', text: this.error }] : []),
		...failures().map((p) => ({ id: `queue-${p.id}`, text: p.error })),
		...(board.error ? [{ id: 'board', text: board.error }] : [])
	]);

	constructor() {
		onMount(() => {
			const abort = new AbortController();
			void watchStats(abort.signal);
			void watchQueue(abort.signal);
			const t = setInterval(() => (this.nowMs = Date.now()), 60_000);
			void loadBoard();
			void loadForgejo();
			local.getLocal({}).then((r) => (this.#repos = r.repos), () => {});
			loadStarred().catch(() => {});
			return () => {
				abort.abort();
				clearInterval(t);
			};
		});
		followBoard();
	}

	setRepo = setRepo;
	cardLink = (c: Parameters<typeof cardHref>[1]) => cardHref({ goal: resolve('/local/goal'), issue: resolve('/local/issue') }, c);
	/** A starred repository's branches: each opens its local changes. */
	branches = (path: string) => {
		const r = this.stars.find((s) => s.path === path);
		return [...(r?.worktrees ?? []), ...(r?.more ?? [])].map((w) => ({
			label: w.branch || w.label,
			hint: w.summary || (w.main ? 'main checkout' : ''),
			href: review(w)
		}));
	};

	// A snoozed or muted row leaves at once, before the server's next snapshot says so; a row of another repository
	// than the chosen one doesn't show.
	#keep = (r: OverviewRow) => !hidden(r.member?.url ?? '') && prRowInRepo(this.filter, this.#forge, r.member?.repo ?? '', r.member?.url ?? '');
	#lane = (l: OverviewLane): LaneData<Row> => ({
		id: l.id,
		label: l.label,
		short: l.countLabel,
		empty: l.empty,
		summary: l.summary || undefined,
		rows: l.rows.filter(this.#keep).map(row),
		parked: l.parked.filter(this.#keep).map(row)
	});
	setWaiting = (open: boolean) => {
		this.waitingOpen = open;
		localStorage.setItem(WAITING_KEY, open ? 'open' : 'closed');
	};

	async #run(call: () => Promise<unknown>) {
		try {
			await call();
			this.error = '';
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	}
	refresh = () => this.#run(() => queue.refresh({}));
	/** When a PR can be snoozed until, for the phone's sheet. */
	presets = $state.raw<SnoozePreset[]>([]);
	loadPresets = (m: PullRequest) => {
		this.presets = [];
		return this.#run(async () => (this.presets = await snoozePresets(m, this.s?.login ?? '')));
	};
	snooze = (m: PullRequest, until: bigint, on: string[]) => snooze(m.url, until, on);
	/** A lane's count: the queue, filtered to this lane's PRs. */
	showLane = async (id: string) => {
		const f = this.s?.filters;
		if (!f) return;
		await this.#run(() => queue.editViewFilters({ filters: { ...f, lane: id } }));
		await goto(resolve('/queue'));
	};
}
