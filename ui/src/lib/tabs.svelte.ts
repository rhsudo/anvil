// The open pull requests, as the tab strip shows them: kept for the window's session (sessionStorage), so a reload
// keeps them and a new window starts empty. The rules live in tabs.ts.
import { closed, opened, retitled, type OpenPr } from './tabs.ts';

const KEY = 'anvil.tabs';

function load(): OpenPr[] {
	try {
		const saved: unknown = JSON.parse(sessionStorage.getItem(KEY) ?? '[]');
		return Array.isArray(saved) ? (saved as OpenPr[]) : [];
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

function set(list: OpenPr[]) {
	if (list === tabs.list) return;
	tabs.list = list;
	save();
}

export const openTab = (pr: OpenPr) => set(opened(tabs.list, pr));

/** Names an open tab; never opens one (see `retitled`). */
export const retitleTab = (pr: OpenPr) => set(retitled(tabs.list, pr));

/** Closes `key`; returns the tab to show instead when it was the one showing (see `closed`). */
export function closeTab(key: string, current: string | null): OpenPr | null | undefined {
	const result = closed(tabs.list, key, current);
	tabs.list = result.list;
	save();
	return result.next;
}
