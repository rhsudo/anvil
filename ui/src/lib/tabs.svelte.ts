// The open tabs (pull requests and local reviews), as the tab strip shows them: kept in localStorage, so a reload and a
// restart of the app keep them. The rules live in tabs.ts.
import { closed, opened, retitled, updated, type OpenTab } from './tabs.ts';

const KEY = 'anvil.tabs';

function load(): OpenTab[] {
	try {
		const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
		return Array.isArray(saved) ? (saved as OpenTab[]) : [];
	} catch {
		// No storage (a private window) or a damaged entry: start empty.
		return [];
	}
}

export const tabs = $state({ list: typeof localStorage === 'undefined' ? [] : load() });

function save() {
	try {
		localStorage.setItem(KEY, JSON.stringify(tabs.list));
	} catch {
		// Storage full or refused: the tabs still work for this page's life.
	}
}

function set(list: OpenTab[]) {
	if (list === tabs.list) return;
	tabs.list = list;
	save();
}

export const openTab = (tab: OpenTab) => set(opened(tabs.list, tab));

/** Names an open tab; never opens one (see `retitled`). */
export const retitleTab = (tab: OpenTab) => set(retitled(tabs.list, tab));

/** Keeps a preview tab (the reader acted in it), or marks work finished in it; see `updated`. */
export const updateTab = (key: string, change: { preview?: boolean; fresh?: boolean }) => set(updated(tabs.list, key, change));

/** Closes `key`; returns the tab to show instead when it was the one showing (see `closed`). */
export function closeTab(key: string, current: string | null): OpenTab | null | undefined {
	const result = closed(tabs.list, key, current);
	tabs.list = result.list;
	save();
	return result.next;
}
