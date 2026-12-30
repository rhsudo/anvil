// The Review list's behaviour, written once for both layouts (Desktop.svelte, Phone.svelte): the rows and their bands, the
// search box, the filters' choices, saved views, briefings and every call to the server. The list is the server's
// (../queue.svelte.ts).
import { onMount } from 'svelte';
import { create } from '@bufbuild/protobuf';
import { ConnectError } from '@connectrpc/connect';
import { prKey, type PullRequestData, type QueueGroup } from '@anvil/design-system';
import { resolve } from '$app/paths';
import { ai, aiOff, loadAi } from '#lib/ai.svelte.ts';
import { queue } from '#lib/api.ts';
import { forgejo, loadForgejo } from '#lib/forgejo.svelte.ts';
import { localPrQuery, prParams } from '#lib/links.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { act, failures, snooze, snoozePresets, store, visibleRows, watchQueue } from '#lib/queue.svelte.ts';
import { queueRow } from '#lib/queueRows.ts';
import { LabelFilterSchema, type QueueFilters, type QueueRow, type SnoozePreset } from '../../client/anvil/v1/queue_pb.ts';

export type Row = PullRequestData & { source: QueueRow };

/** One filter with a list of choices. */
export interface Choice {
	label: string;
	value: string;
	options: { value: string; label: string }[];
	set: (value: string) => void;
}

const options = (pairs: [string, string][]) => pairs.map(([value, label]) => ({ value, label }));
const named = (names: string[] = []) => names.map((n): [string, string] => [n, n]);
const within = options([0, 7, 14, 30, 90, 180, 365].map((d) => [String(d), d ? `${d} days` : 'Any time']));

/** A PR's page: a Local PR's by its url, a forge's by repository and number. */
export const prHref = (m: { url: string; repo: string; number: number } | undefined) => {
	const local = localPrQuery(m?.url ?? '');
	return local ? `${resolve('/local/pr')}?${local}` : resolve('/pr/[owner]/[repo]/[index]', prParams(m?.repo ?? '', m?.number ?? 0));
};

/** The Review list of one page: create it as the page starts. It outlives a change of layout, with what was typed. */
export class ReviewList {
	readonly s = $derived(store.snapshot);
	readonly f = $derived(this.s?.filters);
	readonly streamError = $derived(store.streamError);
	/** No forge is set up: only Local PRs are listed. */
	readonly noForge = $derived(forgejo.setUp === false);
	readonly rows: Row[] = $derived(visibleRows(this.s).map(({ row, starred }) => queueRow(row, starred, prHref(row.member))));
	// The server sorts and groups; consecutive rows with one group key make a band, labelled and counted by the server.
	readonly groups = $derived.by(() => {
		const bands: QueueGroup<Row>[] = [];
		this.rows.forEach((row, i) => {
			const key = row.source.groupKey;
			const last = bands.at(-1);
			if (last && this.rows[i - 1]?.source.groupKey === key) last.rows.push(row);
			else {
				const g = this.s?.groups.find((x) => x.key === key);
				bands.push({ label: g?.label ?? key, count: g?.count, rows: [row] });
			}
		});
		return bands;
	});
	readonly grouped = $derived((this.f?.groupBy ?? 'none') !== 'none' && this.rows.some((r) => r.source.groupKey));
	readonly activeId = $derived(this.s?.views?.activeId ?? '');
	readonly active = $derived(this.s?.views?.views.find((v) => v.id === this.activeId));
	/** The view that is open differs from what it saved. */
	readonly modified = $derived(!!this.active && !!this.s?.views?.modified.includes(this.active.id));

	actionError = $state('');
	newView = $state('');
	/** What Snooze offers for the row it was opened on. */
	presets = $state.raw<SnoozePreset[]>([]);
	/** The row whose briefing is open, by its `prKey`. */
	expanded = $state<string | null>(null);
	/** Why a row's briefing didn't start, by its PR's url. */
	briefErrors = $state<Record<string, string>>({});
	/** Why Brief all or Cancel was refused. */
	briefingError = $state('');

	// The search box follows the server's filters except while the user is in it, so a snapshot that predates the
	// last keystroke never rewrites what they typed.
	query = $state('');
	searching = $state(false);
	#typing: ReturnType<typeof setTimeout> | undefined;

	constructor() {
		onMount(() => {
			const abort = new AbortController();
			void watchQueue(abort.signal);
			void loadForgejo();
			return () => abort.abort();
		});
		$effect(() => {
			const server = this.f?.query ?? '';
			if (this.#typing === undefined && !this.searching) this.query = server;
		});
		$effect(() => {
			if (assistant()) void loadAi();
		});
	}

	failures = failures;

	async #run(call: () => Promise<unknown>) {
		try {
			await call();
			this.actionError = '';
			return true;
		} catch (e) {
			this.actionError = ConnectError.from(e).rawMessage;
			return false;
		}
	}

	refresh = () => this.#run(() => queue.refresh({}));

	// An edit sends every filter, so one made before the last one's snapshot came must carry it too, or it undoes it.
	#edits: Partial<QueueFilters> = {};
	#settle: ReturnType<typeof setTimeout> | undefined;
	#last: Promise<unknown> = Promise.resolve();
	/** Runs a change to the filters or views after the ones before it. */
	#inTurn(call: () => Promise<unknown>) {
		const turn = this.#last.then(() => this.#run(call));
		this.#last = turn;
		return turn;
	}
	#forget = () => {
		clearTimeout(this.#settle);
		this.#edits = {};
	};

	edit = (change: Partial<QueueFilters>) => {
		if (!this.f) return;
		clearTimeout(this.#settle);
		const edits = (this.#edits = { ...this.#edits, ...change });
		const filters = { ...this.f, ...edits };
		void this.#inTurn(() => queue.editViewFilters({ filters })).then((done) => {
			if (this.#edits !== edits) return;
			if (!done) this.#forget();
			// shortcut: a second for the snapshot to follow the answer; the answer should carry the filters if that is too short.
			else this.#settle = setTimeout(this.#forget, 1000);
		});
	};
	sortBy = (change: Partial<NonNullable<QueueFilters['sort']>>) => {
		const sort = this.#edits.sort ?? this.f?.sort;
		if (sort) this.edit({ sort: { ...sort, ...change } });
	};
	/** Sets one filter back, by its chip's key; every filter without one. */
	clear = (key = '') => {
		this.#forget();
		return this.#inTurn(() => queue.clearQueueFilter({ key }));
	};

	search = (value: string) => {
		this.query = value;
		clearTimeout(this.#typing);
		this.#typing = setTimeout(() => {
			this.#typing = undefined;
			this.edit({ query: this.query });
		}, 150);
	};

	/** What narrows the list, with the server's own names for people, repositories and labels. */
	readonly filterBy: Choice[] = $derived.by(() => {
		const { f, s, edit } = this;
		if (!f) return [];
		return [
			{ label: 'Show', value: f.involvement, set: (v) => edit({ involvement: v }), options: options([['all', 'All'], ['mine', 'Mine'], ['review', 'Review requested'], ['authored', 'Authored'], ['response', 'Needs my response']]) },
			{ label: 'Author', value: f.author, set: (v) => edit({ author: v }), options: options([['all', 'Anyone'], ...named(s?.options?.authors)]) },
			{ label: 'Repository', value: f.repo, set: (v) => edit({ repo: v, repos: [] }), options: options([['all', 'All'], ...named(s?.options?.repos)]) },
			{
				label: 'Label',
				value: f.labels?.unlabelled ? '-' : (f.labels?.names[0] ?? ''),
				// A message, not a plain object: the filters it joins are one, and protobuf-es refuses a plain nested value.
				set: (v) => edit({ labels: create(LabelFilterSchema, { names: v && v !== '-' ? [v] : [], match: 'any', unlabelled: v === '-' }) }),
				options: options([['', 'Any'], ['-', 'No labels'], ...named(s?.options?.labels)])
			},
			{ label: 'Status', value: f.status, set: (v) => edit({ status: v }), options: options([['all', 'All'], ['ready', 'Ready'], ['draft', 'Draft']]) },
			{ label: 'Read', value: f.readStatus, set: (v) => edit({ readStatus: v }), options: options([['all', 'All'], ['unread', 'Unread'], ['read', 'Read']]) },
			{ label: 'Conflicts', value: f.merge, set: (v) => edit({ merge: v }), options: options([['all', 'Any'], ['conflicts', 'Has conflicts']]) }
		];
	});
	readonly dates: Choice[] = $derived.by(() => {
		const { f, edit } = this;
		if (!f) return [];
		return [
			{ label: 'Updated within', value: String(f.updatedWithin), set: (v) => edit({ updatedWithin: Number(v) }), options: within },
			{ label: 'Created within', value: String(f.createdWithin), set: (v) => edit({ createdWithin: Number(v) }), options: within }
		];
	});
	readonly sorting: Choice[] = $derived.by(() => {
		const { f, sortBy } = this;
		if (!f) return [];
		return [
			{
				label: 'Sort',
				value: f.sort?.key ?? 'priority',
				set: (v) => sortBy({ key: v }),
				options: options([['priority', 'Priority'], ['updated', 'Updated'], ['created', 'Created'], ['size', 'Size'], ['status', 'Review status'], ['author', 'Author'], ['repo', 'Repository'], ['title', 'Title']])
			},
			{ label: 'Direction', value: f.sort?.direction ?? 'asc', set: (v) => sortBy({ direction: v }), options: options([['asc', 'Ascending'], ['desc', 'Descending']]) }
		];
	});
	readonly grouping: Choice = $derived({
		label: 'Group',
		value: this.f?.groupBy || 'none',
		set: (v: string) => this.edit({ groupBy: v }),
		options: options([['none', 'None'], ['action', 'Action'], ['repository', 'Repository']])
	});

	view = (action: Parameters<typeof queue.viewAction>[0]['action']) => {
		this.#forget();
		return this.#inTurn(() => queue.viewAction({ action }));
	};

	/** Saves the list as it is now under the name typed. */
	saveView = async () => {
		const name = this.newView.trim();
		if (name && (await this.view({ case: 'create', value: { name } }))) this.newView = '';
	};
	rename = async (name: string) => {
		if (this.active && name) await this.view({ case: 'rename', value: { id: this.active.id, name } });
	};

	#url = (row: Row) => row.source.member?.url ?? '';
	star = (row: Row) => {
		const url = this.#url(row);
		act({ url, field: 'starred', value: !row.starred }, () => queue.setStarred({ urls: [url], starred: !row.starred }));
	};
	mute = (url: string, muted: boolean) => act({ url, field: 'muted', value: muted }, () => queue.setMuted({ urls: [url], muted }));
	loadPresets = (row: Row) => {
		this.presets = [];
		const m = row.source.member;
		if (m) void this.#run(async () => (this.presets = await snoozePresets(m, this.s?.login ?? '')));
	};
	snooze = (row: Row, until: bigint, on: string[] = []) => snooze(this.#url(row), until, on);
	unsnooze = (url: string) => act({ url, field: 'snoozed', value: false }, () => queue.unsnooze({ urls: [url] }));

	readonly briefings = $derived(this.s?.briefings);
	/** There is something to brief, or to say about it. The counts are the whole queue's, so a chip that empties the list
	 * keeps the bar, and its chips, to go back. */
	readonly briefingShows = $derived.by(() => {
		const b = this.briefings;
		return !!(b?.ready || b?.stale || b?.failed || b?.none || b?.running || this.briefingError || b?.error);
	});
	/** The run, in words. */
	readonly briefingRun = $derived.by(() => {
		const b = this.briefings;
		if (!b?.running) return '';
		const current = this.s?.rows.find((r) => r.member?.url === b.current)?.member;
		return `Briefing ${Math.min(b.done + 1, b.total)}/${b.total}${current ? ` · #${current.number}` : ''}…`;
	});
	/** Why nothing can be briefed: no model is set up. */
	readonly briefingsOff = $derived(aiOff() ? ai.unavailable : '');
	readonly briefingChips = $derived.by(() => {
		const b = this.briefings;
		const on = this.f?.briefing || 'all';
		return [
			{ value: 'all', label: 'All' },
			{ value: 'ready', label: `Ready ${b?.ready ?? 0}` },
			{ value: 'stale', label: `Out of date ${b?.stale ?? 0}` },
			...(b?.failed ? [{ value: 'failed', label: `Failed ${b.failed}` }] : []),
			{ value: 'none', label: `None ${b?.none ?? 0}` }
		].map((c) => ({ ...c, on: c.value === on }));
	});

	async #briefing(call: () => Promise<unknown>) {
		try {
			await call();
			this.briefingError = '';
		} catch (e) {
			this.briefingError = ConnectError.from(e).rawMessage;
		}
	}
	briefAll = () => this.#briefing(() => queue.briefAll({}));
	cancelBriefing = () => this.#briefing(() => queue.cancelBriefing({}));
	toggleBriefing = (row: Row) => (this.expanded = this.expanded === prKey(row) ? null : prKey(row));
	brief = async (row: Row) => {
		const url = this.#url(row);
		try {
			await queue.brief({ url });
			this.briefErrors[url] = '';
		} catch (e) {
			this.briefErrors[url] = ConnectError.from(e).rawMessage;
		}
	};
}
