import type { SearchResponse } from '../client/anvil/v1/search_pb.ts';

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
