// The open tabs and the one showing, as the tab strip shows them: kept in localStorage, so a reload and a restart of the
// app keep them. The rules live in tabs.ts.
import { closed, openedBeside, parseTabs, pinned, unpinned, updated, visited, type Tab } from './tabs.ts';

const KEY = 'anvil.tabs';
const ACTIVE = 'anvil.tabs.active';

const newId = () => crypto.randomUUID();

function load(): { list: Tab[]; active: string } {
	try {
		const list = parseTabs(JSON.parse(localStorage.getItem(KEY) ?? '[]'), newId);
		const active = localStorage.getItem(ACTIVE) ?? '';
		return { list, active: list.some((t) => t.id === active) ? active : (list.at(-1)?.id ?? '') };
	} catch {
		// No storage (a private window) or a damaged entry: start empty.
		return { list: [], active: '' };
	}
}

export const tabs = $state(typeof localStorage === 'undefined' ? { list: [] as Tab[], active: '' } : load());

function set(list: Tab[], active = tabs.active) {
	if (list === tabs.list && active === tabs.active) return;
	tabs.list = list;
	tabs.active = active;
	try {
		localStorage.setItem(KEY, JSON.stringify(list));
		localStorage.setItem(ACTIVE, active);
	} catch {
		// Storage full or refused: the tabs still work for this page's life.
	}
}

/** The page showing is now `url`: the tab showing follows, or a new one opens when it is held (see `visited`). */
export function visit(url: string, held: (t: Tab) => boolean, entered: boolean) {
	const r = visited(tabs.list, tabs.active, url, held, newId(), entered);
	set(r.list, r.active);
}

/** Shows `id`; the caller goes to its address. */
export const activate = (id: string) => set(tabs.list, id);

/** A new tab at `url` beside the one showing, which keeps showing. */
export const openBeside = (url: string) => set(openedBeside(tabs.list, tabs.active, url, newId()));

/** A new tab showing `url`, at the end; the caller goes there. */
export function openNew(url: string) {
	const id = newId();
	set([...tabs.list, { id, url, title: '' }], id);
}

export const updateTab = (id: string, change: Partial<Pick<Tab, 'title' | 'fresh'>>) => set(updated(tabs.list, id, change));

export const pin = (id: string) => set(pinned(tabs.list, id));

export const unpin = (id: string) => set(unpinned(tabs.list, id));

/** Closes the tabs `close` picks (never a pinned one); returns the tab to show next, or null when none is left. */
export function closeTabs(close: (t: Tab) => boolean): Tab | null {
	const r = closed(tabs.list, close, tabs.active);
	set(r.list, r.next ?? '');
	return r.list.find((t) => t.id === r.next) ?? null;
}
