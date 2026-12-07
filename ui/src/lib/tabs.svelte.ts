// The open tabs (pull requests and local reviews), as the tab strip shows them: kept for the window's session (sessionStorage), so a reload
// keeps them and a new window starts empty. The rules live in tabs.ts.
import { closed, opened, retitled, type OpenTab } from './tabs.ts';

const KEY = 'anvil.tabs';

function load(): OpenTab[] {
	try {
		const saved: unknown = JSON.parse(sessionStorage.getItem(KEY) ?? '[]');
		return Array.isArray(saved) ? (saved as OpenTab[]) : [];
	} catch {
		// No storage (a private window) or a damaged entry: start empty.
		return [];
	}
}

export const tabs = $state({ list: typeof sessionStorage === 'undefined' ? [] : load() });

function save() {
	try {
		sessionStorage.setItem(KEY, JSON.stringify(tabs.list));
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

/** Closes `key`; returns the tab to show instead when it was the one showing (see `closed`). */
export function closeTab(key: string, current: string | null): OpenTab | null | undefined {
	const result = closed(tabs.list, key, current);
	tabs.list = result.list;
	save();
	return result.next;
}
