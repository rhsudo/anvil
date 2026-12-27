// Every page of Anvil as the phone knows it: its tab, its name in the top bar until it has its own title, and whether it
// has a phone layout. A page without one says so (Phone.svelte) and offers its desktop version.
import type { RouteId } from '$app/types';
import type { PhoneTabData } from '@anvil/design-system';
import { openOf } from '#lib/inbox/machine.ts';

export type PhoneTab = 'inbox' | 'work' | 'review' | 'sessions' | 'more';

/** The five tabs, each with its own page. */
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
	back?: '/inbox';
	/** Whether the phone's layout has it: `ready`, `never` (VS Code, which says so itself: OpenOnComputer.svelte), or the issue
	 * that will draw it. */
	layout: 'ready' | 'never' | `ANVIL-${number}`;
}

const PAGES: Record<RouteId, PhonePage> = {
	'/inbox': { tab: 'inbox', name: 'Inbox', root: true, layout: 'ready' },
	'/issues': { tab: 'work', name: 'Work', root: true, layout: 'ANVIL-445' },
	'/goals': { tab: 'work', name: 'Work', root: true, layout: 'ANVIL-445' },
	'/work': { tab: 'work', name: 'Work', root: true, layout: 'ANVIL-445' },
	'/new-issue': { tab: 'work', name: 'New issue', layout: 'ready' },
	'/lane': { tab: 'work', name: 'Lane', layout: 'ANVIL-445' },
	'/local/issue': { tab: 'work', name: 'Issue', layout: 'ANVIL-445' },
	'/local/goal': { tab: 'work', name: 'Goal', layout: 'ANVIL-445' },
	'/queue': { tab: 'review', name: 'Review', root: true, layout: 'ready' },
	'/pr/[owner]/[repo]/[index]': { tab: 'review', name: 'Pull request', layout: 'ready' },
	'/local/pr': { tab: 'review', name: 'Pull request', layout: 'ready' },
	'/local/review': { tab: 'review', name: 'Local review', layout: 'ANVIL-444' },
	'/sessions': { tab: 'sessions', name: 'Sessions', root: true, layout: 'ready' },
	'/local/terminal': { tab: 'sessions', name: 'Session', layout: 'ANVIL-446' },
	'/more': { tab: 'more', name: 'More', root: true, layout: 'ready' },
	'/overview': { tab: 'more', name: 'Overview', layout: 'ANVIL-447' },
	'/local': { tab: 'more', name: 'Local', layout: 'ANVIL-447' },
	'/': { tab: 'more', name: 'Settings', layout: 'ANVIL-447' },
	'/workbench': { tab: 'review', name: 'VS Code', layout: 'never' }
};

export const PR_TABS = ['summary', 'changes', 'commits', 'checks', 'guide', 'review'] as const;
export type PrTab = (typeof PR_TABS)[number];
/** A pull request's tabs that wait for a phone layout, each with the issue that will draw it: the phone says so on the tab,
 * and offers its desktop version. The others are drawn by `Phone<Tab>.svelte` in lib/pr. */
export const WAITING_TABS: Partial<Record<PrTab, `ANVIL-${number}`>> = {
	changes: 'ANVIL-444',
	commits: 'ANVIL-444',
	checks: 'ANVIL-444',
	guide: 'ANVIL-444',
	review: 'ANVIL-444'
};

/** The page at this address. What is open in the Inbox (its query) is a page of its own on the phone, opened from the list. */
export function phonePage(route: RouteId, query: Parameters<typeof openOf>[0]): PhonePage {
	const { kind } = route === '/inbox' ? openOf(query) : { kind: 'nothing' };
	if (kind === 'nothing') return PAGES[route];
	return { tab: 'inbox', name: 'Inbox', back: '/inbox', layout: 'ready' };
}
