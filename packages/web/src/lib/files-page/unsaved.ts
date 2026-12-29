// An edit of a file that isn't saved yet, kept in this browser by its folder and path, with the hash of the version it
// started from: a phone may drop a page it locked with, and a sign-in may end. Never logged.
const key = (root: string, path: string) => `anvil.unsaved.file.${JSON.stringify([root, path])}`;

export interface Unsaved {
	text: string;
	hash: string;
}

export function unsavedEdit(root: string, path: string, storage: Storage = localStorage): Unsaved | undefined {
	try {
		const kept = JSON.parse(storage.getItem(key(root, path)) ?? 'null') as Partial<Unsaved> | null;
		if (typeof kept?.text === 'string' && typeof kept.hash === 'string') return { text: kept.text, hash: kept.hash };
	} catch {
		// No storage, or a damaged entry: there is no edit to take up.
	}
}

/** Whether the browser took it: a full or blocked storage does not, and the page then says so. */
export function keepEdit(root: string, path: string, edit: Unsaved, storage: Storage = localStorage): boolean {
	try {
		storage.setItem(key(root, path), JSON.stringify(edit));
		return true;
	} catch (e) {
		console.error('An edit of a file could not be kept in this browser:', (e as Error).name);
		return false;
	}
}

export function forgetEdit(root: string, path: string, storage: Storage = localStorage) {
	try {
		storage.removeItem(key(root, path));
	} catch {
		// It was never kept.
	}
}
