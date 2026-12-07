// Open pull requests in the tab strip: which are open, in what order, and which to show when one closes. Plain
// functions over a list, so the rules are tested without a browser (tabs.test.ts); tabs.svelte.ts holds the state.

export interface OpenPr {
	/** `owner/name`. */
	repo: string;
	number: number;
	/** Empty until the PR's page has loaded it. */
	title: string;
}

/** A PR's identity across repositories: numbers restart at 1 in each. */
export const tabKey = (pr: Pick<OpenPr, 'repo' | 'number'>) => `${pr.repo}#${pr.number}`;

/** The list with `pr` open: added at the end when new, its title refreshed when known, its place kept. */
export function opened(list: OpenPr[], pr: OpenPr): OpenPr[] {
	const at = list.findIndex((t) => tabKey(t) === tabKey(pr));
	if (at < 0) return [...list, pr];
	if (!pr.title || pr.title === list[at].title) return list;
	return list.map((t, i) => (i === at ? { ...t, title: pr.title } : t));
}

/** The list with `pr`'s title known, when its tab is open. A closed tab stays closed: a page that finishes loading
 * just after its tab was closed must not bring the tab back. */
export function retitled(list: OpenPr[], pr: OpenPr): OpenPr[] {
	return list.some((t) => tabKey(t) === tabKey(pr)) ? opened(list, pr) : list;
}

/**
 * The list without `key`, and where to go: `next` is undefined when the closed tab was not the one showing, the
 * neighbour that takes its place (the one after it, else the one before) when it was, and null when none is left.
 */
export function closed(list: OpenPr[], key: string, current: string | null): { list: OpenPr[]; next: OpenPr | null | undefined } {
	const at = list.findIndex((t) => tabKey(t) === key);
	if (at < 0) return { list, next: undefined };
	const rest = list.filter((_, i) => i !== at);
	if (key !== current) return { list: rest, next: undefined };
	return { list: rest, next: rest[at] ?? rest[at - 1] ?? null };
}
