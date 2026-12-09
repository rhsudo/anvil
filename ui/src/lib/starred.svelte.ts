// Repositories the reader starred on Local: the Overview shows them. Kept in this browser (the window's storage).
const KEY = 'anvil.starredRepos';

export const starred = $state({ paths: JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '[]') as string[] });

export function toggleStar(path: string) {
	starred.paths = starred.paths.includes(path) ? starred.paths.filter((p) => p !== path) : [...starred.paths, path];
	localStorage.setItem(KEY, JSON.stringify(starred.paths));
}
