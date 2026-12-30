// What the reader has reviewed in the open PR: each file's changed symbols (from its structure response, to find one's
// way) and Viewed state (from the server), plus the ticks in flight. Files are ticked Viewed, not symbols; while a
// tick runs, the file shows as expected.
import { pr } from './api.ts';
import { startRequest } from './optimistic.ts';
import type { FileNoise, PrFile, SymbolRow, ViewedState } from '../client/anvil/v1/pr_pb.ts';

/** Where a jump lands: a symbol row, or the other end of a move. */
export type Place = Pick<SymbolRow, 'side' | 'line' | 'end'>;

/** A PR as the page names it; a local review (G14) names its worktree and comparison instead. */
export interface PrRef {
	owner: string;
	repo: string;
	index: number;
	local?: LocalRef;
}

/** A local review: the worktree's folder, the compare mode and the base (empty: the default branch). */
export interface LocalRef {
	path: string;
	mode: string;
	base: string;
}

interface FileReview {
	symbols: SymbolRow[];
	summary: string;
	state?: ViewedState;
	/** Its quiet changes under the reader's filter, once classified. */
	noise?: FileNoise;
}
interface Tick {
	id: number;
	path: string;
	/** Empty: the file itself. */
	ids: string[];
	viewed: boolean;
	state: 'pending' | 'failed';
	error: string;
}

export const review: {
	files: Record<string, FileReview>;
	ticks: Tick[];
	folded: Record<string, boolean>;
	/** Per file, how many Viewed answers have landed: a structure response sent before one keeps the newer state. */
	answers: Record<string, number>;
	/** Per file, the new lines last jumped to: a hunk read before that has one of them opens. */
	aims: Record<string, { start: number; end: number }>;
	/** Per file, what the reader opened of what its diff hides, for the visit (keys: `changes/hidden.ts`). */
	opened: Record<string, string[]>;
} = $state({ files: {}, ticks: [], folded: {}, answers: {}, aims: {}, opened: {} });

let nextId = 0;

/** A new PR: forget the last one's. */
export function resetReview() {
	review.files = {};
	review.ticks = [];
	review.folded = {};
	review.answers = {};
	review.aims = {};
	review.opened = {};
}

export const openHidden = (path: string, keys: string[]) => (review.opened[path] = [...(review.opened[path] ?? []).filter((k) => !keys.includes(k)), ...keys]);

/** Whether a file's diff is folded to its header: a file ticked Viewed as a whole folds, unticked it opens again; a
 * file the PR opens with Viewed starts folded. Ticking its symbols one by one leaves it open. */
export const folded = (path: string, initial = false) => review.folded[path] ?? initial;
export const unfold = (path: string) => (review.folded[path] = false);

/** How many Viewed answers the file has had: read before a structure request, handed back to `setSymbols`. */
export const answersFor = (path: string) => review.answers[path] ?? 0;

/** A structure response: its Viewed state counts only if no tick's answer landed since it was asked for (`asked`). */
export function setSymbols(
	path: string,
	symbols: SymbolRow[],
	summary: string,
	state: ViewedState | undefined,
	asked: number
) {
	const fresh = state && asked === answersFor(path);
	review.files[path] = { ...review.files[path], symbols, summary, state: fresh ? state : review.files[path]?.state };
}

export function setNoise(path: string, noise: FileNoise | undefined) {
	review.files[path] = { ...(review.files[path] ?? { symbols: [], summary: '' }), noise };
}

export function setViewedStates(states: ViewedState[]) {
	for (const s of states) {
		review.files[s.path] = { ...(review.files[s.path] ?? { symbols: [], summary: '' }), state: s };
		review.answers[s.path] = answersFor(s.path) + 1;
	}
}

/** The files read again, with marks made on another device since (`shown`: as the page has them; `asked`: the answers there
 * were when they were asked for). A file changes its mark and never its fold: it may be the one being read. */
export function setMarks(shown: PrFile[], read: PrFile[], asked: Record<string, number>) {
	const initial = Object.fromEntries(shown.map((f) => [f.path, f.viewed]));
	for (const { path, viewed } of read) {
		const was = fileViewed(path, initial[path]);
		if (viewed === was || inFlight(path).length || answersFor(path) !== (asked[path] ?? 0)) continue;
		review.folded[path] ??= was;
		setViewedStates([{ ...(review.files[path]?.state ?? { path, ids: [], done: 0, total: 0 }), viewed } as ViewedState]);
	}
}

/** Ticks or unticks symbols of one file, or whole files (`ids` empty). */
export function tick(prRef: PrRef, paths: string[], ids: string[], viewed: boolean) {
	const id = nextId++;
	const entries = paths.map((path) => ({ id, path, ids, viewed, state: 'pending' as const, error: '' }));
	review.ticks = [...review.ticks, ...entries];
	// A file ticked as a whole folds; a failed tick puts each file's fold back as it was.
	const before = paths.map((path) => [path, review.folded[path]] as const);
	if (!ids.length) for (const path of paths) review.folded[path] = viewed;
	startRequest(
		async () => setViewedStates((await pr.setViewed({ pr: prRef, paths, ids, viewed })).files),
		(state, error) => {
			review.ticks = review.ticks.map((t) => (t.id === id ? { ...t, state, error } : t));
			if (state === 'failed' && !ids.length)
				for (const [path, was] of before) {
					if (was === undefined) delete review.folded[path];
					else review.folded[path] = was;
				}
		},
		() => (review.ticks = review.ticks.filter((t) => t.id !== id))
	);
}

const inFlight = (path: string) => review.ticks.filter((t) => t.path === path && t.state === 'pending');

/** Its Viewed mark is being taken back: until that is saved, the server still counts it as read. */
export const unticking = (path: string) => inFlight(path).some((t) => !t.viewed);

/** Whether the file reads Viewed, with ticks in flight applied. */
export function fileViewed(path: string, initial = false): boolean {
	const file = inFlight(path).findLast((t) => !t.ids.length);
	return file ? file.viewed : (review.files[path]?.state?.viewed ?? initial);
}

export const failedTicks = () => review.ticks.filter((t) => t.state === 'failed');
