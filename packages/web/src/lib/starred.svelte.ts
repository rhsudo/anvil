// Repositories the reader starred on Local: the Overview shows them. Anvil keeps them (a setting), so every browser and the
// app show the same.
import type { Settings } from '../client/anvil/v1/settings_pb.ts';
import { settings } from './api.ts';

/** Where a browser kept its own before Anvil did: handed over once, and dropped only once Anvil has them. */
const KEY = 'anvil.starredRepos';
const mine = () => JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '[]') as string[];

export const starred = $state({ paths: mine() });

// One call at a time, so the last answer is the newest.
let last: Promise<unknown> = Promise.resolve();
function call(work: () => Promise<Settings | undefined>): Promise<void> {
	const turn = last.then(async () => {
		starred.paths = (await work())?.starredRepos ?? [];
	});
	last = turn.catch(() => {});
	return turn;
}

async function star(paths: string[], on: boolean) {
	const { outcome } = await settings.changeSetting({ change: { case: 'star', value: { paths, on } } });
	if (outcome.case !== 'saved') throw new Error(outcome.case === 'refused' ? outcome.value : 'Anvil did not save the star.');
	return outcome.value;
}

/** Reads the stars, handing over this browser's own first. A failure is thrown, and leaves them kept here for the next time. */
export const loadStarred = () =>
	call(async () => {
		const kept = mine();
		if (!kept.length) return (await settings.getSettings({})).settings;
		const all = await star(kept, true);
		localStorage.removeItem(KEY);
		return all;
	});

export function toggleStar(path: string) {
	const on = !starred.paths.includes(path);
	return call(() => star([path], on));
}
