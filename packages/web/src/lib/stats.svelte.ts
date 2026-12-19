// The Overview dashboard's numbers: one stream (a browser allows 6 connections to Anvil), counted by the server for
// the chosen repository and pushed as they change.
import { overview } from './api.ts';
import type { WatchStatsResponse } from '../client/anvil/v1/overview_pb.ts';

const REPO_KEY = 'anvil.overview.repo';

/** The latest dashboard, and the repository it is for (an added repository's folder; empty for all). */
export const stats = $state({ latest: undefined as WatchStatsResponse | undefined, repo: '' });

let current: AbortController | undefined;

/** Reads the dashboard until `signal` aborts, reconnecting after a failure (Anvil restarted) and at once after `setRepo`. */
export async function watchStats(signal: AbortSignal) {
	stats.repo = localStorage.getItem(REPO_KEY) ?? '';
	while (!signal.aborted) {
		const run = new AbortController();
		current = run;
		const stop = () => run.abort();
		signal.addEventListener('abort', stop, { once: true });
		try {
			// eslint-disable-next-line svelte/prefer-svelte-reactivity -- read once per connection, never reactive
			const request = { repo: stats.repo, utcOffsetMinutes: -new Date().getTimezoneOffset() };
			for await (const s of overview.watchStats(request, { signal: run.signal })) stats.latest = s;
		} catch {
			if (signal.aborted) return;
		} finally {
			signal.removeEventListener('abort', stop);
		}
		// A new repository: start again now; a failure: wait first, unless a new repository is chosen meanwhile.
		if (!run.signal.aborted)
			await new Promise((r) => {
				setTimeout(r, 3000);
				run.signal.addEventListener('abort', r, { once: true });
			});
	}
}

/** Follows `repo` from now on, and after a reload. */
export function setRepo(repo: string) {
	localStorage.setItem(REPO_KEY, repo);
	stats.repo = repo;
	// Never another repository's numbers: nothing until the new one's arrive.
	stats.latest = undefined;
	current?.abort();
}
