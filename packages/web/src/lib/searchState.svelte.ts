import { ConnectError } from '@connectrpc/connect';
import type { FetchedPage, SearchResponse } from '../client/anvil/v1/search_pb.ts';
import { search } from './api.ts';
import { draftFor, keepDraft } from './drafts.ts';

export type SearchAnswerState =
	| { kind: 'loading' }
	| { kind: 'error'; message: string }
	| { kind: 'done'; response: SearchResponse };
export type PageAnswerState =
	| { kind: 'loading' }
	| { kind: 'failed'; message: string }
	| { kind: 'done'; page: FetchedPage };
/** What was typed, and its answer: a web address's is the page itself, anything else's a search. */
export type SearchTurn =
	| { kind: 'search'; query: string; answer: SearchAnswerState }
	| { kind: 'page'; query: string; answer: PageAnswerState };

const ADDRESS = /^https?:\/\/\S+$/i;

function messageOf(e: unknown): string {
	const error = ConnectError.from(e);
	return error.rawMessage || error.message;
}

async function searchFor(query: string): Promise<SearchAnswerState> {
	try {
		return { kind: 'done', response: await search.search({ query }) };
	} catch (e) {
		return { kind: 'error', message: messageOf(e) };
	}
}

async function open(url: string): Promise<PageAnswerState> {
	try {
		const { outcome } = await search.fetch({ url });
		if (outcome.case === 'page') return { kind: 'done', page: outcome.value };
		return { kind: 'failed', message: outcome.value?.message ?? 'no answer' };
	} catch (e) {
		return { kind: 'failed', message: messageOf(e) };
	}
}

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

/** A pane's searches and opened pages, for the computer's (SearchPane) and the phone's (PhoneSearch): create it as its component starts. */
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
		if (ADDRESS.test(query)) {
			history.push({ kind: 'page', query, answer: { kind: 'loading' } });
			history[at] = { kind: 'page', query, answer: await open(query) };
		} else {
			history.push({ kind: 'search', query, answer: { kind: 'loading' } });
			history[at] = { kind: 'search', query, answer: await searchFor(query) };
		}
		this.loading = false;
	};
}
