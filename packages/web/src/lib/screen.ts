// The screen the app reopens on: which URLs are kept (`anvil.screen`), what a saved one needs to load, and where a gone
// one falls back to. Plain functions, so the rule is tested without a browser (screen.test.ts); the layout wires it.
import { closed, samePage, type Tab } from './tabs.ts';

export const SCREEN_KEY = 'anvil.screen';

const ORIGIN = 'http://x';

const bare = (path: string) => path === '/workbench' || path.startsWith('/workbench/') || path.startsWith('/workbench?');

/** Whether to keep `url` (path and query) as the last screen: never the workbench's iframe, nor `/` on the first load
 * (the app always opens there, and the saved screen must survive until the restore has read it). */
export const shouldSave = (url: string, first: boolean) => !bare(url) && !(first && url === '/');

/** A saved screen, or null when the entry is damaged, foreign (another origin) or the workbench's. */
export function parseSaved(raw: unknown): string | null {
	if (typeof raw !== 'string' || !raw.startsWith('/') || raw.startsWith('//')) return null;
	try {
		const url = new URL(raw, ORIGIN);
		if (url.origin !== ORIGIN) return null;
		const path = url.pathname + url.search;
		return bare(path) ? null : path;
	} catch {
		return null;
	}
}

/** What loading `url` needs, so a saved screen is checked before it is shown. */
export type Check =
	| { kind: 'goal'; id: string }
	| { kind: 'issue'; id: string }
	| { kind: 'local'; path: string; mode: string; base: string }
	| { kind: 'pr'; owner: string; repo: string; index: number }
	| { kind: 'page' }
	| { kind: 'unknown' };

const PAGES = ['/', '/inbox', '/overview', '/queue', '/local', '/files', '/issues', '/goals', '/work', '/local/terminal'];

export function checkFor(url: string): Check {
	const { pathname, searchParams: q } = new URL(url, ORIGIN);
	const get = (name: string) => q.get(name) ?? '';
	if (PAGES.includes(pathname)) return { kind: 'page' };
	if (pathname === '/local/goal') return { kind: 'goal', id: get('id') };
	if (pathname === '/local/issue') return { kind: 'issue', id: get('id') };
	if (pathname === '/local/review') return { kind: 'local', path: get('path'), mode: q.get('mode') ?? 'all', base: get('base') };
	const pr = /^\/pr\/([^/]+)\/([^/]+)\/(\d+)$/.exec(pathname);
	if (pr) return { kind: 'pr', owner: decodeURIComponent(pr[1]), repo: decodeURIComponent(pr[2]), index: Number(pr[3]) };
	return { kind: 'unknown' };
}

/** Where to reopen: `saved` when it loads, else its nearest parent that does: a goal → Goals, an issue → Issues, a PR or
 * local review → the tab closing it would show (its neighbour), else the Overview. */
export function restore(saved: string, exists: boolean, tabs: Tab[]): string {
	const check = checkFor(saved);
	if (check.kind === 'unknown') return '/overview';
	if (exists) return saved;
	switch (check.kind) {
		case 'goal':
			return '/goals';
		case 'issue':
			return '/issues';
		case 'pr':
		case 'local': {
			// The gone page's neighbour, even when its tab is pinned (closing never takes a pinned tab, so it is left out
			// here first).
			const gone = tabs.find((t) => samePage(t.url, saved));
			const rest = gone ? tabs.map((t) => (t.id === gone.id ? { ...t, pinned: false } : t)) : tabs;
			const next = gone ? closed(rest, (t) => t.id === gone.id, gone.id).next : null;
			return tabs.find((t) => t.id === next && t.id !== gone?.id)?.url ?? '/overview';
		}
		case 'page':
			return '/overview';
	}
}

/** Where the restore goes once its check has answered: `restore`'s answer while the window still shows the bare `/` it
 * opened on, else nowhere (the reader moved during the check, and their choice stands). */
export const reopenTo = (current: string, saved: string, exists: boolean, tabs: Tab[]) =>
	current === '/' ? restore(saved, exists, tabs) : null;
