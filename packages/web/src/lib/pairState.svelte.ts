// Pair's client state: per-repository turns from the server's WatchPair snapshots and the requests that open, ask,
// stop and clear a repository's conversation. Domain state stays on the server; this file is a projection plus the
// in-flight flags of the reader's own actions.
import type { pair } from './api.ts';
import type { OpenPairResponse, PairTurn } from '../client/anvil/v1/pair_pb.ts';
import type { PairAttachment } from '../client/anvil/v1/pair_pb.ts';

export type PairClient = typeof pair;

/** One repository's conversation and the reader's action state for it. */
export interface PairRepoState {
	/** Oldest first, as WatchPair sends them: the whole snapshot replaces this on every read. */
	turns: PairTurn[];
	running: boolean;
	/** The last failure running an answer, from the server's snapshot. */
	error: string;
	loaded: boolean;
	/** Why the last WatchPair read failed; cleared by the next snapshot. */
	streamError: string;
	/** Why the reader's last Open, Ask, Stop or Clear was refused or failed. */
	actionError: string;
	asking: boolean;
	stopping: boolean;
	clearing: boolean;
}

export const EMPTY_PAIR: PairRepoState = {
	turns: [],
	running: false,
	error: '',
	loaded: false,
	streamError: '',
	actionError: '',
	asking: false,
	stopping: false,
	clearing: false
};

export const pairState = $state<{ repos: Record<string, PairRepoState> }>({ repos: {} });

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

/**
 * Reads one repository's Pair snapshot: its turns/running/error replace the projection, it is marked loaded and
 * streamError clears. The WatchPair stream is held until `done(running)` holds (default: its first message) or `signal`
 * ends it. Returns whether an answer runs; a failure sets streamError.
 */
export async function readPair(
	repo: string,
	client: PairClient,
	done: (running: boolean) => boolean = () => true,
	signal?: AbortSignal
): Promise<boolean> {
	const state = ensurePair(repo);
	const abort = new AbortController();
	const ends = signal ? AbortSignal.any([abort.signal, signal]) : abort.signal;
	let heard = false;
	try {
		for await (const snap of client.watchPair({ path: repo }, { signal: ends })) {
			heard = true;
			state.turns = snap.turns;
			state.running = snap.running;
			state.error = snap.error;
			state.loaded = true;
			state.streamError = '';
			if (done(snap.running)) return snap.running;
		}
		if (!heard) state.streamError = 'Pair sent no conversation.';
	} catch (e) {
		if (!signal?.aborted) state.streamError = errorMessage(e);
	} finally {
		abort.abort();
	}
	return state.running;
}

/** Holds WatchPair until no answer runs, so its end is known whatever the chat's own stream lost; a stream that broke is
 * asked for again, `ms` later. */
export async function followPair(repo: string, client: PairClient, signal: AbortSignal, ms = 300): Promise<void> {
	while (!signal.aborted) {
		const running = await readPair(repo, client, (r) => !r, signal);
		if (!running && !pairFor(repo).streamError) return;
		await new Promise((r) => setTimeout(r, ms));
	}
}

/** Reads the snapshot until `done(running)` holds (default: no answer runs), at most `tries` times, `ms` apart. */
export async function settlePair(
	repo: string,
	client: PairClient,
	done: (running: boolean) => boolean = (running) => !running,
	tries = 40,
	ms = 250
): Promise<void> {
	for (let i = 0; i < tries; i++) {
		if (done(await readPair(repo, client))) return;
		await new Promise((r) => setTimeout(r, ms));
	}
}

/** Opens the repository's pi chat with `model` (empty: the settings' model); undefined when refused (actionError). */
export async function openPairChat(repo: string, model: string, client: PairClient): Promise<OpenPairResponse | undefined> {
	const state = ensurePair(repo);
	state.actionError = '';
	try {
		return await client.openPair({ path: repo, model });
	} catch (e) {
		state.actionError = errorMessage(e);
		return undefined;
	}
}

/** Sends the reader's question and attachments to `model` (empty: the settings' model); the pi chat shows the answer
 * and `settlePair` reads Pair's turn once it ends. */
export async function askPair(
	repo: string,
	text: string,
	attachments: PairAttachment[],
	client: PairClient,
	model = ''
): Promise<void> {
	const state = ensurePair(repo);
	state.actionError = '';
	state.asking = true;
	try {
		await client.ask({ path: repo, text, attachments, model });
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

/** Starts the repository's conversation afresh; true when the server cleared it. */
export async function clearPair(repo: string, client: PairClient): Promise<boolean> {
	const state = ensurePair(repo);
	state.actionError = '';
	state.clearing = true;
	try {
		await client.clearPair({ path: repo });
		return true;
	} catch (e) {
		state.actionError = errorMessage(e);
		return false;
	} finally {
		state.clearing = false;
	}
}

/** Clears all Pair client state (tests, and a reload baseline). */
export function resetPairState(): void {
	pairState.repos = {};
}
