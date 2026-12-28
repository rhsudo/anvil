// A comment typed on an issue and not sent, kept in this browser by issue: a phone may drop a page it locked with, so it is
// not the tab's storage (as a pull request's texts, ../typed.ts). Never logged.
const key = (id: string) => `anvil.unsent.issue.${id}`;

export function unsentComment(id: string, storage: Storage = localStorage) {
	try {
		return storage.getItem(key(id)) ?? '';
	} catch {
		return '';
	}
}

/** Keeps the text; a blank one is forgotten. A full or blocked storage never stops the typing. */
export function keepComment(id: string, text: string, storage: Storage = localStorage) {
	try {
		if (text.trim()) storage.setItem(key(id), text);
		else storage.removeItem(key(id));
	} catch (e) {
		console.error('A comment being typed could not be kept in this browser:', (e as Error).name);
	}
}
