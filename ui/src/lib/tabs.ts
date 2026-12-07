// The tab strip's tabs: open pull requests and local reviews, which are open, in what order, and which to show when one
// closes. Plain functions over a list, so the rules are tested without a browser (tabs.test.ts); tabs.svelte.ts holds
// the state.

export interface OpenPr {
	/** `owner/name`. */
	repo: string;
	number: number;
	/** Empty until the PR's page has loaded it. */
	title: string;
}

/** A local review: one tab per checkout folder, showing the review as it was last left (its compare mode and base). */
export interface OpenLocal {
	path: string;
	/** The review's query (`path=…&mode=…`), so the tab returns to the review as it was last left. */
	query: string;
	/** "branch · folder"; empty until the review has loaded. */
	title: string;
}

export type OpenTab = OpenPr | OpenLocal;

/** A tab's identity: a PR by repository and number (numbers restart at 1 in each), a local review by its folder. */
export const tabKey = (t: Pick<OpenPr, 'repo' | 'number'> | Pick<OpenLocal, 'path'>) => ('path' in t ? `local:${t.path}` : `${t.repo}#${t.number}`);

/** The list with `tab` open: added at the end when new, its place kept. A known title (and a local review's address)
 * replaces the old one; an empty title never erases one. */
export function opened(list: OpenTab[], tab: OpenTab): OpenTab[] {
	const at = list.findIndex((t) => tabKey(t) === tabKey(tab));
	if (at < 0) return [...list, tab];
	const old = list[at];
	const next = { ...old, ...tab, title: tab.title || old.title };
	if (JSON.stringify(next) === JSON.stringify(old)) return list;
	return list.map((t, i) => (i === at ? next : t));
}

/** The list with `pr`'s title known, when its tab is open. A closed tab stays closed: a page that finishes loading
 * just after its tab was closed must not bring the tab back. */
export function retitled(list: OpenTab[], tab: OpenTab): OpenTab[] {
	return list.some((t) => tabKey(t) === tabKey(tab)) ? opened(list, tab) : list;
}

/**
 * The list without `key`, and where to go: `next` is undefined when the closed tab was not the one showing, the
 * neighbour that takes its place (the one after it, else the one before) when it was, and null when none is left.
 */
export function closed(list: OpenTab[], key: string, current: string | null): { list: OpenTab[]; next: OpenTab | null | undefined } {
	const at = list.findIndex((t) => tabKey(t) === key);
	if (at < 0) return { list, next: undefined };
	const rest = list.filter((_, i) => i !== at);
	if (key !== current) return { list: rest, next: undefined };
	return { list: rest, next: rest[at] ?? rest[at - 1] ?? null };
}
