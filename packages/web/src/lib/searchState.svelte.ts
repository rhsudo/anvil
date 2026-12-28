import { ConnectError } from '@connectrpc/connect';
import type { SearchResponse } from '../client/anvil/v1/search_pb.ts';
import { search } from './api.ts';
import { draftFor, keepDraft } from './drafts.ts';

export type SearchAnswerState =
	| { kind: 'loading' }
	| { kind: 'error'; message: string }
	| { kind: 'done'; response: SearchResponse };
export type SearchTurn = { query: string; answer: SearchAnswerState };

/** Search turns per pane key; client-only, kept while the app runs so switching console tabs keeps history. */
export const searchTurns = $state<Record<string, SearchTurn[]>>({});

/** The turns for a pane key, read-only (safe inside $derived). */
export function searchTurnsFor(key: string): SearchTurn[] {
	return searchTurns[key] ?? [];
}

/** The mutable turn list for a pane key, created on first use; pushes must go through this proxy. */
export function searchHistoryFor(key: string): SearchTurn[] {
	if (!searchTurns[key]) searchTurns[key] = [];
	return searchTurns[key];
}

/** A pane's searches, for the computer's (SearchPane) and the phone's (PhoneSearch): create it as its component starts. */
export class Searches {
	loading = $state(false);
	/** Typed and not sent yet. */
	draft = $state('');
	readonly turns = $derived.by(() => searchTurnsFor(this.#key));
	readonly #key: string;

	constructor(key = 'search') {
		this.#key = key;
		const name = `search.${key}`;
		this.draft = draftFor(name);
		$effect(() => keepDraft(name, this.draft));
	}

	ask = async (raw: string) => {
		const query = raw.trim();
		if (!query || this.loading) return;
		this.loading = true;
		const history = searchHistoryFor(this.#key);
		const at = history.length;
		history.push({ query, answer: { kind: 'loading' } });
		try {
			const response = await search.search({ query });
			history[at].answer = { kind: 'done', response };
		} catch (e) {
			const error = ConnectError.from(e);
			history[at].answer = { kind: 'error', message: error.rawMessage || error.message };
		} finally {
			this.loading = false;
		}
	};
}
