// The model queue's calls as the runs the reader started: a guide's text and each of its pictures are calls of one run,
// which one Stop ends, as are the briefings of Brief all.
import type { QueuedCall } from './queueLinks.ts';

type Call = QueuedCall & { label: string };

/** What makes two calls one run: their kind, and what they are about. */
function runKey({ kind, pr, chatId, repo }: Call): string {
	return JSON.stringify([kind, chatId, repo, pr && [pr.owner, pr.repo, pr.index, pr.local && [pr.local.path, pr.local.mode, pr.local.base]]]);
}

/** Each run once, those running first; one with any call running isn't `waiting`. */
export function modelRuns<C extends Call>(running: C[], waiting: C[]): { key: string; call: C; waiting: boolean }[] {
	const runs = [...running, ...waiting].map((call, i) => ({ key: runKey(call), call, waiting: i >= running.length }));
	return runs.filter((r, i) => runs.findIndex((x) => x.key === r.key) === i);
}
