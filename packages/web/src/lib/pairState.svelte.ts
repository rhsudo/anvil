// Pair's client state: per-repository turns from the server's WatchPair snapshots, the requests that start and stop an
// answer, the global archive search, and which turn a History hit asked the pane to show. Domain state stays on the
// server; this file is a projection plus the in-flight flags of the reader's own actions.
import type { pair } from './api.ts';
import type { PairArchiveHit, PairTurn } from '../client/anvil/v1/pair_pb.ts';
import type { PairAttachment } from '../client/anvil/v1/pair_pb.ts';

export type PairClient = typeof pair;

/** One repository's conversation and the reader's action state for it. */
export interface PairRepoState {
	/** Oldest first, as WatchPair sends them: the whole snapshot replaces this on every response. */
	turns: PairTurn[];
	running: boolean;
	/** The last failure running an answer, from the server's snapshot. */
	error: string;
	loaded: boolean;
	/** Why the WatchPair stream failed or ended last; cleared by the next snapshot. */
	streamError: string;
	/** Why the reader's last Ask, Stop or Search was refused or failed. */
	actionError: string;
	asking: boolean;
	stopping: boolean;
}

export interface PairArchiveState {
	hits: PairArchiveHit[];
	loading: boolean;
	error: string;
	query: string;
	searched: boolean;
}

export interface PairFocus {
	repo: string;
	turnId: string;
}

export const EMPTY_PAIR: PairRepoState = {
	turns: [],
	running: false,
	error: '',
	loaded: false,
	streamError: '',
	actionError: '',
	asking: false,
	stopping: false
};

export const pairState = $state<{
	repos: Record<string, PairRepoState>;
	archive: PairArchiveState;
	focus: PairFocus | null;
}>({
	repos: {},
	archive: { hits: [], loading: false, error: '', query: '', searched: false },
	focus: null
});

function emptyArchive(): PairArchiveState {
	return { hits: [], loading: false, error: '', query: '', searched: false };
}

/** A repository's state, read-only (safe inside $derived); a repository not watched yet reads EMPTY_PAIR. */
export function pairFor(repo: string): PairRepoState {
	return pairState.repos[repo] ?? EMPTY_PAIR;
}

function ensurePair(repo: string): PairRepoState {
	if (!pairState.repos[repo]) pairState.repos[repo] = { ...EMPTY_PAIR, turns: [] };
	return pairState.repos[repo];
}

/** A Connect or transport failure's message, without importing the generated client at runtime. */
export function errorMessage(e: unknown): string {
	if (e && typeof e === 'object') {
		const o = e as { rawMessage?: unknown; message?: unknown };
		if (typeof o.rawMessage === 'string' && o.rawMessage) return o.rawMessage;
		if (typeof o.message === 'string' && o.message) return o.message;
	}
	return String(e);
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
	return new Promise((resolve) => {
		if (signal.aborted) return resolve();
		const timer = setTimeout(() => {
			signal.removeEventListener('abort', onAbort);
			resolve();
		}, ms);
		const onAbort = () => {
			clearTimeout(timer);
			resolve();
		};
		signal.addEventListener('abort', onAbort, { once: true });
	});
}

/**
 * Watches one repository's Pair conversation: each snapshot replaces turns/running/error, marks it loaded and clears
 * streamError. After an error or a clean end it reconnects until `signal` aborts; a failure sets streamError and it
 * keeps retrying. Never returns until aborted.
 */
export async function watchPair(
	repo: string,
	client: PairClient,
	signal: AbortSignal,
	retryMs = 1000
): Promise<void> {
	const state = ensurePair(repo);
	while (!signal.aborted) {
		try {
			const stream = client.watchPair({ path: repo }, { signal });
			for await (const snap of stream) {
				if (signal.aborted) break;
				state.turns = snap.turns;
				state.running = snap.running;
				state.error = snap.error;
				state.loaded = true;
				state.streamError = '';
			}
			if (signal.aborted) break;
		} catch (e) {
			if (signal.aborted) break;
			state.streamError = errorMessage(e);
		}
		await pause(retryMs, signal);
	}
}

/** Sends the reader's question and attachments; the server's WatchPair snapshots bring the answer. */
export async function askPair(
	repo: string,
	text: string,
	attachments: PairAttachment[],
	client: PairClient
): Promise<void> {
	const state = ensurePair(repo);
	state.actionError = '';
	state.asking = true;
	try {
		await client.ask({ path: repo, text, attachments });
	} catch (e) {
		state.actionError = errorMessage(e);
	} finally {
		state.asking = false;
	}
}

/** Stops the repository's running answer; WatchPair shows its turn Stopped. */
export async function stopPair(repo: string, client: PairClient): Promise<void> {
	const state = ensurePair(repo);
	state.actionError = '';
	state.stopping = true;
	try {
		await client.stopPair({ path: repo });
	} catch (e) {
		state.actionError = errorMessage(e);
	} finally {
		state.stopping = false;
	}
}

/** Searches every repository's Pair archive; a blank query clears the hits without a call. */
export async function searchPairArchive(query: string, client: PairClient): Promise<void> {
	const q = query.trim();
	const archive = pairState.archive;
	if (!q) {
		pairState.archive = emptyArchive();
		return;
	}
	archive.error = '';
	archive.query = q;
	archive.searched = true;
	archive.loading = true;
	try {
		const r = await client.searchArchive({ query: q });
		archive.hits = r.hits;
	} catch (e) {
		archive.hits = [];
		archive.error = errorMessage(e);
	} finally {
		archive.loading = false;
	}
}

/** Asks a Pair pane to show the turn a History hit names. */
export function focusTurn(repo: string, turnId: string): void {
	pairState.focus = { repo, turnId };
}

/** Clears all Pair client state (tests, and a reload baseline). */
export function resetPairState(): void {
	pairState.repos = {};
	pairState.archive = emptyArchive();
	pairState.focus = null;
}
