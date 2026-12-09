// The tab strip's tabs: open pull requests and local reviews, which are open, in what order, and which to show when one
// closes. Plain functions over a list, so the rules are tested without a browser (tabs.test.ts); tabs.svelte.ts holds
// the state.

export interface OpenPr {
	/** `owner/name`. */
	repo: string;
	number: number;
	/** Empty until the PR's page has loaded it. */
	title: string;
	/** The page's query (`tab=review`), so the tab returns to the sub-tab it was left on. */
	query?: string;
	/** A preview: the next tab opened by a visit replaces it, until the reader acts in it. */
	preview?: boolean;
	/** Work finished here while another tab showed (a guide or a review); cleared when the tab shows. */
	fresh?: boolean;
}

/** A local review: one tab per checkout folder, showing the review as it was last left (its compare mode and base). */
export interface OpenLocal {
	path: string;
	/** The review's query (`path=…&mode=…`), so the tab returns to the review as it was last left. */
	query: string;
	/** "branch · folder"; empty until the review has loaded. */
	title: string;
	preview?: boolean;
	fresh?: boolean;
}

export type OpenTab = OpenPr | OpenLocal;

/** A tab's identity: a PR by repository and number (numbers restart at 1 in each), a local review by its folder. */
export const tabKey = (t: Pick<OpenPr, 'repo' | 'number'> | Pick<OpenLocal, 'path'>) => ('path' in t ? `local:${t.path}` : `${t.repo}#${t.number}`);

/** The list with `tab` open: added at the end when new, its place kept. A new preview takes the old preview's place
 * instead. A known title (and an address) replaces the old one; an empty title never erases one. An open tab stays a
 * preview only while each visit is one and its address holds: a changed address (another sub-tab, mode or base) is the
 * reader acting in it. `preview` and `fresh` left out keep what the tab had. */
export function opened(list: OpenTab[], tab: OpenTab): OpenTab[] {
	const at = list.findIndex((t) => tabKey(t) === tabKey(tab));
	if (at < 0) {
		const p = tab.preview ? list.findIndex((t) => t.preview) : -1;
		return p < 0 ? [...list, tab] : list.map((t, i) => (i === p ? tab : t));
	}
	const old = list[at];
	const moved = 'query' in tab && tab.query !== undefined && 'query' in old && old.query !== undefined && tab.query !== old.query;
	const next: OpenTab = { ...old, ...tab, title: tab.title || old.title };
	// Flags are kept only when set, so a tab that never was a preview reads as it did before.
	const preview = tab.preview === undefined ? old.preview : !!old.preview && tab.preview && !moved;
	const fresh = tab.fresh ?? old.fresh;
	delete next.preview;
	delete next.fresh;
	if (preview) next.preview = true;
	if (fresh) next.fresh = true;
	if (JSON.stringify(next) === JSON.stringify(old)) return list;
	return list.map((t, i) => (i === at ? next : t));
}

/** The list with `pr`'s title known, when its tab is open. A closed tab stays closed: a page that finishes loading
 * just after its tab was closed must not bring the tab back. */
export function retitled(list: OpenTab[], tab: OpenTab): OpenTab[] {
	return list.some((t) => tabKey(t) === tabKey(tab)) ? opened(list, tab) : list;
}

/** The list with `key` changed by `change` (a preview kept, work marked fresh), or the same list when nothing differs. */
export function updated(list: OpenTab[], key: string, change: { preview?: boolean; fresh?: boolean }): OpenTab[] {
	const at = list.findIndex((t) => tabKey(t) === key);
	if (at < 0) return list;
	const old = list[at];
	const next = { ...old, ...change };
	return !!next.preview === !!old.preview && !!next.fresh === !!old.fresh ? list : list.map((t, i) => (i === at ? next : t));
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
