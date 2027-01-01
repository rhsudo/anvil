// The tab strip: every tab is a page of the app, as a browser's are. A visit changes the tab showing; a pinned tab
// stays on its page, so a visit from it opens in a new tab beside it, and it closes only once unpinned. Plain functions
// over a list, so the rules are tested without a browser (tabs.test.ts); tabs.svelte.ts holds the state.

export interface Tab {
	id: string;
	/** Path and query: the page as it was last left (a PR's sub-tab, a review's mode). */
	url: string;
	/** The page's own title; empty until it has loaded (then `pageName` names it). */
	title: string;
	pinned?: boolean;
	/** Work finished here while another tab showed (a guide or a review); cleared when the tab shows. */
	fresh?: boolean;
	/** The pages this tab came through, the last one last: where a page's back link goes. */
	trail?: Place[];
}

/** A page left behind: its address as it was, and its name. */
export interface Place {
	url: string;
	name: string;
}

/** How many pages a tab's trail keeps. */
const TRAIL = 20;

const ORIGIN = 'http://x';

/** What names a page apart from its view: another issue, goal, folder or Local PR (`n`) is another page; another
 * sub-tab is not. */
const IDENTITY = ['id', 'path', 'key', 'project', 'n'];

/** Whether `a` and `b` are the same page (a PR's sub-tab or a review's mode may differ). */
export function samePage(a: string, b: string): boolean {
	const x = new URL(a, ORIGIN);
	const y = new URL(b, ORIGIN);
	return x.pathname === y.pathname && IDENTITY.every((k) => x.searchParams.get(k) === y.searchParams.get(k));
}

const NAMES: Record<string, string> = {
	'/settings': 'Settings',
	'/inbox': 'Inbox',
	'/overview': 'Overview',
	'/queue': 'Pull requests',
	'/issues': 'Issues',
	'/new-issue': 'New issue',
	'/goals': 'Goals',
	'/work': 'Work queue',
	'/lanes': 'Initiatives',
	'/local': 'Local',
	'/files': 'Files',
	'/local/review': 'Local review',
	'/local/terminal': 'Session'
};

/** The address a tab keeps for the page at `url`: without a one-off `terminal` (the terminal page's Collapse adds it to
 * a local review; kept, it would reopen a panel closed since). */
export function tabUrl(url: string): string {
	const u = new URL(url, ORIGIN);
	if (!u.searchParams.has('terminal')) return url;
	u.searchParams.delete('terminal');
	return u.pathname + u.search;
}

/** A tab's name before its page has titled it, from its address. */
export function pageName(url: string): string {
	const { pathname } = new URL(url, ORIGIN);
	const pr = /^\/pr\/([^/]+)\/([^/]+)\/(\d+)$/.exec(pathname);
	if (pr) return `${decodeURIComponent(pr[2])} #${pr[3]}`;
	return NAMES[pathname] ?? pathname.split('/').filter(Boolean).pop() ?? 'Anvil';
}

/** The trail of `tab` once it shows `url`, another page: the page it leaves joins it, or, returning to the trail's last
 * page, that one goes. A listed page goes by its own name: some set no title, so the tab's may be the page's before. */
function trailTo(tab: Tab, url: string): Place[] {
	const trail = tab.trail ?? [];
	const last = trail.at(-1);
	if (last && samePage(last.url, url)) return trail.slice(0, -1);
	const name = NAMES[new URL(tab.url, ORIGIN).pathname] ?? (tab.title || pageName(tab.url));
	return [...trail, { url: tab.url, name }].slice(-TRAIL);
}

/** Where a new tab beside the one at `at` goes: right after it, or after the pinned ones when it is pinned. */
const besideAt = (list: Tab[], at: number) => (at < 0 ? list.length : list[at].pinned ? list.filter((t) => t.pinned).length : at + 1);

const inserted = (list: Tab[], where: number, tab: Tab) => [...list.slice(0, where), tab, ...list.slice(where)];

/**
 * The reader visited `url` while `active` showed. The tab showing follows the visit, unless it is held (pinned, or a
 * review runs in it) and the visit leaves its page: then the visit opens in a new tab beside it. Returns the list and
 * the tab now showing. `entered`: the window opened on `url` (a link from outside, a typed address), so it came from no page.
 */
export function visited(list: Tab[], active: string, url: string, held: (t: Tab) => boolean, newId: string, entered = false): { list: Tab[]; active: string } {
	const at = list.findIndex((t) => t.id === active);
	const tab = at < 0 ? undefined : list[at];
	if (tab?.url === url) return { list, active };
	if (tab && (samePage(tab.url, url) || !held(tab))) {
		const change = samePage(tab.url, url) ? { url } : { url, title: '', trail: entered ? [] : trailTo(tab, url) };
		return { list: list.map((t, i) => (i === at ? { ...t, ...change } : t)), active };
	}
	return { list: inserted(list, besideAt(list, at), { id: newId, url, title: '' }), active: newId };
}

/** `url` in a new tab beside `active`, which keeps showing (a ⌘-click or middle-click on a link). */
export const openedBeside = (list: Tab[], active: string, url: string, newId: string): Tab[] =>
	inserted(
		list,
		besideAt(
			list,
			list.findIndex((t) => t.id === active)
		),
		{ id: newId, url, title: '' }
	);

/** The list with `id` changed (its title learnt, work marked fresh), or the same list when nothing differs. */
export function updated(list: Tab[], id: string, change: Partial<Pick<Tab, 'title' | 'fresh'>>): Tab[] {
	const at = list.findIndex((t) => t.id === id);
	if (at < 0) return list;
	const old = list[at];
	const next = { ...old, ...change };
	if (!next.fresh) delete next.fresh;
	return next.title === old.title && !!next.fresh === !!old.fresh ? list : list.map((t, i) => (i === at ? next : t));
}

/** Pins `id`: it joins the pinned tabs on the left and stays on its page (a visit from it opens a new tab). */
export function pinned(list: Tab[], id: string): Tab[] {
	const tab = list.find((t) => t.id === id);
	if (!tab || tab.pinned) return list;
	const rest = list.filter((t) => t.id !== id);
	return inserted(rest, rest.filter((t) => t.pinned).length, { ...tab, pinned: true });
}

/** Unpins `id`: it becomes the first ordinary tab, which can be closed. */
export function unpinned(list: Tab[], id: string): Tab[] {
	const tab = list.find((t) => t.id === id);
	if (!tab?.pinned) return list;
	const next: Tab = { ...tab };
	delete next.pinned;
	const rest = list.filter((t) => t.id !== id);
	return inserted(rest, rest.filter((t) => t.pinned).length, next);
}

/**
 * The list without the tabs `close` picks (never a pinned one), and what shows next: `active` when it stays, else its
 * neighbour (the next ordinary tab, else the one before), else the last pinned tab. With nothing left, `next` is null:
 * the caller opens a new tab.
 */
export function closed(list: Tab[], close: (t: Tab) => boolean, active: string): { list: Tab[]; next: string | null } {
	const shut = (t: Tab) => !t.pinned && close(t);
	const rest = list.filter((t) => !shut(t));
	if (rest.some((t) => t.id === active)) return { list: rest, next: active };
	const at = list.findIndex((t) => t.id === active);
	const stays = (t: Tab) => !shut(t) && !t.pinned;
	const after = list.slice(at + 1).find(stays);
	const before = list.slice(0, Math.max(at, 0)).findLast(stays);
	return { list: rest, next: (after ?? before ?? rest.findLast((t) => t.pinned))?.id ?? null };
}

/** Whether a saved address is a path of this app. A browser reads `/\host` as `//host`, and drops a tab or newline first. */
const isPath = (url: unknown): url is string => typeof url === 'string' && /^\/(?![/\\\t\n\r])/.test(url);

/** A saved address as it is now: Settings was at `/` before it had its own. */
export const moved = (url: string) => url.replace(/^\/(?=$|\?)/, '/settings');

/** A saved list (this shape, or the older pull request and local review tabs), cleaned: a damaged entry is dropped,
 * and the pinned tabs come first. */
export function parseTabs(raw: unknown, newId: () => string): Tab[] {
	if (!Array.isArray(raw)) return [];
	const list = raw.flatMap((t: unknown): Tab[] => {
		if (typeof t !== 'object' || t === null) return [];
		const o = t as Record<string, unknown>;
		const title = typeof o.title === 'string' ? o.title : '';
		if (typeof o.id === 'string' && isPath(o.url)) {
			const trail = Array.isArray(o.trail)
				? o.trail.flatMap((p: Partial<Place> | null): Place[] => (isPath(p?.url) && typeof p.name === 'string' ? [{ url: moved(p.url), name: p.name }] : []))
				: undefined;
			return [{ id: o.id, url: moved(o.url), title, ...(o.pinned === true ? { pinned: true } : {}), ...(trail ? { trail } : {}) }];
		}
		// Before every page had a tab: a local review by its folder, a PR by its repository and number.
		const query = typeof o.query === 'string' && o.query ? `?${o.query}` : '';
		if (typeof o.path === 'string') return [{ id: newId(), url: `/local/review${query}`, title }];
		if (typeof o.repo === 'string' && typeof o.number === 'number') return [{ id: newId(), url: `/pr/${o.repo}/${o.number}${query}`, title }];
		return [];
	});
	return [...list.filter((t) => t.pinned), ...list.filter((t) => !t.pinned)];
}

/** What a tab's dot reads its work by: a PR by its repository and number, a local review by its folder. */
export function workKey(url: string): string | null {
	const u = new URL(url, ORIGIN);
	if (u.pathname === '/local/review') return `local:${u.searchParams.get('path') ?? ''}`;
	if (u.pathname === '/local/pr') return `local:${u.searchParams.get('path') ?? ''}#${u.searchParams.get('n') ?? ''}`;
	const pr = /^\/pr\/([^/]+)\/([^/]+)\/(\d+)$/.exec(u.pathname);
	return pr ? `${decodeURIComponent(pr[1])}/${decodeURIComponent(pr[2])}#${pr[3]}` : null;
}

/** A PR's work key, by repository and number; a local review's, by folder; a Local PR's, by folder and number. */
export const tabKey = (t: { repo: string; number: number } | { path: string; number?: number }) =>
	'path' in t ? `local:${t.path}${t.number ? `#${t.number}` : ''}` : `${t.repo}#${t.number}`;
