// The open PR's review threads and the reader's drafts, as the server last answered (G10). Every write answers with
// the threads read again, so this is a projection of Forgejo's state plus SQLite's drafts; the page decides nothing.
import { ConnectError } from '@connectrpc/connect';
import { pr } from './api.ts';
import type { ReviewDraft, ReviewThread, ReviewThreads } from '../client/anvil/v1/pr_pb.ts';
import type { PrRef } from './review.svelte.ts';

/** A line on one side of a file: `before` (the old file) or `after`. */
export interface Spot {
	path: string;
	side: string;
	line: number;
}
/** The open composer: a new comment on a line, a reply to a thread, or a draft being edited. */
export interface Composer extends Spot {
	replyTo?: string;
	draft?: string;
	/** The line's code, for a composer that covers it (a phone's sheet). */
	quote?: string;
	body: string;
}

export const comments = $state<{
	ref?: PrRef;
	data?: ReviewThreads;
	composer?: Composer;
	busy: boolean;
	error: string;
	/** The list of threads whose line left the diff is open (Changes' header). */
	showOutdated: boolean;
}>({ busy: false, error: '', showOutdated: false });

// Local reviews all have owner '', repo '' and index 0: their worktree and mode tell them apart.
const same = (a?: PrRef, b?: PrRef) =>
	!!a && !!b && a.owner === b.owner && a.repo === b.repo && a.index === b.index && JSON.stringify(a.local) === JSON.stringify(b.local);
export const at = (s: Spot) => (t: Spot) => t.path === s.path && t.side === s.side && t.line === s.line;

/** Runs a request for the open PR; its answer replaces the threads. A failure stays on screen, and the drafts stay. */
async function run<T extends { threads?: ReviewThreads }>(call: (ref: PrRef) => Promise<T>): Promise<T | undefined> {
	const ref = comments.ref;
	if (!ref) return;
	comments.busy = true;
	comments.error = '';
	try {
		const r = await call(ref);
		if (same(ref, comments.ref) && r.threads) comments.data = r.threads;
		return r;
	} catch (e) {
		if (same(ref, comments.ref)) comments.error = ConnectError.from(e).rawMessage;
	} finally {
		if (same(ref, comments.ref)) comments.busy = false;
	}
}

export function loadThreads(ref: PrRef) {
	if (!same(ref, comments.ref)) Object.assign(comments, { ref, data: undefined, composer: undefined, error: '' });
	return run((pr_) => pr.getThreads({ pr: pr_ }));
}


/** Whether a line takes a comment: it is in the PR's diff, on its side. */
export function commentable(s: Spot) {
	return !!comments.data?.lines[s.path]?.keys.includes(`${s.side === 'before' ? 'b' : 'a'}${s.line}`);
}

/** Where a thread is, in words. */
export const threadPlace = (t: ReviewThread) => `${t.path}:${t.line}${t.side === 'before' ? ' (old)' : ''}`;
/** The last lines of code a thread was written on. */
export const threadHunk = (t: ReviewThread) => t.diffHunk.split('\n').filter((l) => !l.startsWith('@@')).slice(-4).join('\n');
/** Who resolved a thread, where; empty while it is open. */
export const threadStatus = (t: ReviewThread) =>
	[t.forgejoResolvedBy && `Resolved in Forgejo by ${t.forgejoResolvedBy}`, t.localResolved && 'Resolved (local)'].filter(Boolean).join(' · ');

/** Threads on the current diff. Outdated ones are listed apart (`outdatedThreads`). */
export const threadsAt = (s: Spot): ReviewThread[] => (comments.data?.threads ?? []).filter((t) => !t.outdated && at(s)(t));
export const outdatedThreads = () => (comments.data?.threads ?? []).filter((t) => t.outdated);
/** Drafts of new comments on a line; replies show under their thread. */
export const draftsAt = (s: Spot): ReviewDraft[] => (comments.data?.drafts ?? []).filter((d) => !d.replyTo && at(s)(d));
export const repliesTo = (id: string) => (comments.data?.drafts ?? []).filter((d) => d.replyTo === id);

/** The review puts this draft in its text and not under its line: it was written on an earlier commit, or its line isn't in
 * the diff. A local review sends none. */
export const intoText = (d: ReviewDraft) => !!comments.data && !isLocal() && (d.headSha !== comments.data.headSha || !commentable(d));
/** Drafts with no line in the diff to sit under. */
export const strayDrafts = () => (comments.data?.drafts ?? []).filter((d) => !d.replyTo && !commentable(d));

/** A local review's drafts are kept, never sent (G14b). A Local PR (a local ref with a number) sends them, as a PR. */
export const isLocal = () => !!comments.ref?.local && !comments.ref.index;

/** The new lines a range draft covers (an AI finding on lines 4–9), as `a4 a5 …`: tinted in the diff. */
export function rangesIn(path: string): string {
	const keys: string[] = [];
	for (const d of comments.data?.drafts ?? []) {
		if (d.path !== path || d.replyTo || !d.startLine || d.startLine >= d.line || d.side !== 'after') continue;
		for (let l = d.startLine; l <= d.line; l++) keys.push(`a${l}`);
	}
	return keys.filter((k, i) => keys.indexOf(k) === i).join(' ');
}

/** The lines of a file with something under them, as `after:12 before:3`: the slices re-render when it changes. `composer`:
 * it opens under its line, as on the desktop. */
export function spotsIn(path: string, composer: boolean): string {
	const spots: string[] = [];
	const add = (s: Spot) => s.path === path && spots.push(`${s.side}:${s.line}`);
	for (const t of comments.data?.threads ?? []) if (!t.outdated) add(t);
	for (const d of comments.data?.drafts ?? []) if (!d.replyTo) add(d);
	if (composer && comments.composer && !comments.composer.replyTo && !comments.composer.draft) add(comments.composer);
	return spots
		.filter((s, i) => spots.indexOf(s) === i)
		.sort()
		.join(' ');
}

export const open = (c: Composer) => ((comments.composer = c), (comments.error = ''));
export const close = () => (comments.composer = undefined);

/** Keeps the composer's text as a draft (new, or the draft it edits). */
export async function saveDraft(c: Composer) {
	const r = await run((ref) =>
		pr.saveDraft({
			pr: ref,
			draft: { id: c.draft ?? '', path: c.path, side: c.side, line: c.line, body: c.body, replyTo: c.replyTo ?? '', headSha: comments.data?.headSha ?? '' }
		})
	);
	if (r) close();
}

export const deleteDraft = (id: string) => run((ref) => pr.deleteDraft({ pr: ref, id }));

export async function postNow(c: Composer) {
	const r = await run((ref) =>
		pr.postComment({ pr: ref, path: c.path, side: c.side, line: c.line, body: c.body, replyTo: c.replyTo ?? '', headSha: comments.data?.headSha ?? '' })
	);
	if (r) close();
}

export const submitReview = (event: string, body: string) =>
	run((ref) => pr.submitReview({ pr: ref, event, body, headSha: comments.data?.headSha ?? '' }));

export const setResolved = (threadId: string, resolved: boolean) => run((ref) => pr.setThreadResolved({ pr: ref, threadId, resolved }));
