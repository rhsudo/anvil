// Every page of Anvil as the phone knows it: its tab, its name in the top bar until it has its own title, and whether it
// has a phone layout. A page without one says so (Phone.svelte) and offers its desktop version.
import type { RouteId } from '$app/types';
import type { PhoneTabData } from '@anvil/design-system';
import { openOf } from '#lib/inbox/machine.ts';

export type PhoneTab = 'inbox' | 'work' | 'review' | 'sessions' | 'more';

/** The five tabs, each with its own page. Work opens on its section used last (Phone.svelte). */
export const TABS = [
	{ id: 'inbox', label: 'Inbox', icon: 'inbox', href: '/inbox' },
	{ id: 'work', label: 'Work', icon: 'target', href: '/issues' },
	{ id: 'review', label: 'Review', icon: 'pull-request', href: '/queue' },
	{ id: 'sessions', label: 'Sessions', icon: 'terminal', href: '/sessions' },
	{ id: 'more', label: 'More', icon: 'menu', href: '/more' }
] as const satisfies (PhoneTabData & { id: PhoneTab })[];

export interface PhonePage {
	tab: PhoneTab;
	name: string;
	/** The tab opens on it: the tabs show below it, and it has no Back. */
	root?: true;
	/** Where Back leads, when it isn't the page before. */
	back?: '/inbox' | '/sessions' | '/more' | '/local' | '/settings';
	/** Whether the phone's layout has it: `ready`, `never` (VS Code, which says so itself: OpenOnComputer.svelte), or the issue
	 * that will draw it. */
	layout: 'ready' | 'never' | `ANVIL-${number}`;
}

const PAGES: Record<RouteId, PhonePage> = {
	'/inbox': { tab: 'inbox', name: 'Inbox', root: true, layout: 'ready' },
	'/issues': { tab: 'work', name: 'Work', root: true, layout: 'ready' },
	'/goals': { tab: 'work', name: 'Work', root: true, layout: 'ready' },
	'/work': { tab: 'work', name: 'Work', root: true, layout: 'ready' },
	'/new-issue': { tab: 'work', name: 'New issue', layout: 'ready' },
	'/lane': { tab: 'work', name: 'Lane', layout: 'ready' },
	'/local/issue': { tab: 'work', name: 'Issue', layout: 'ready' },
	'/local/goal': { tab: 'work', name: 'Goal', layout: 'ready' },
	'/queue': { tab: 'review', name: 'Review', root: true, layout: 'ready' },
	'/pr/[owner]/[repo]/[index]': { tab: 'review', name: 'Pull request', layout: 'ready' },
	'/local/pr': { tab: 'review', name: 'Pull request', layout: 'ready' },
	'/local/review': { tab: 'review', name: 'Local review', layout: 'ready' },
	'/sessions': { tab: 'sessions', name: 'Sessions', root: true, layout: 'ready' },
	'/local/terminal': { tab: 'sessions', name: 'Session', layout: 'ready' },
	'/more': { tab: 'more', name: 'More', root: true, layout: 'ready' },
	'/overview': { tab: 'more', name: 'Overview', back: '/more', layout: 'ready' },
	'/local': { tab: 'more', name: 'Local', back: '/more', layout: 'ready' },
	'/files': { tab: 'more', name: 'Files', back: '/more', layout: 'ready' },
	'/settings': { tab: 'more', name: 'Settings', back: '/more', layout: 'ready' },
	// No page: it leads to one (routes/+page.ts).
	'/': { tab: 'inbox', name: 'Anvil', layout: 'ready' },
	'/workbench': { tab: 'review', name: 'VS Code', layout: 'never' }
};

/** A pull request's tabs: a phone draws each with a `Phone<Tab>.svelte`, which lib/pr/Phone.svelte shows. */
export const PR_TABS = ['summary', 'changes', 'commits', 'checks', 'guide', 'review'] as const;

/** What the Sessions tab opens at this address, in place of its list: `pair=<repository>` (empty: to be picked), or `search`. */
export const openInSessions = (query: Pick<URLSearchParams, 'has'>) => (['pair', 'search'] as const).find((k) => query.has(k));

/** The page at this address. What is open in the Inbox or the Sessions tab (its query) is a page of its own on the phone,
 * opened from the list. */
export function phonePage(route: RouteId, query: Parameters<typeof openOf>[0]): PhonePage {
	if (route === '/inbox' && openOf(query).kind !== 'nothing') return { tab: 'inbox', name: 'Inbox', back: '/inbox', layout: 'ready' };
	const open = route === '/sessions' && openInSessions(query);
	if (open) return { tab: 'sessions', name: open === 'pair' ? 'Pair' : 'Search the web', back: '/sessions', layout: 'ready' };
	if (route === '/local' && query.has('repo')) return { ...PAGES[route], name: 'Repository', back: '/local' };
	if (route === '/settings' && query.has('section')) return { ...PAGES[route], back: '/settings' };
	return PAGES[route];
}
